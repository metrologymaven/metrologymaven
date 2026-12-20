//! Toolkit-neutral shell panel. Journal notifications invalidate the projection; the
//! next render observes that change. A short poll also sees other process commits.
mod visual;
use crate::{
    actions::chips::{self, ActionError, Kind, ResultOf, Reviewer},
    diff::header::ProposalHeader,
    gates::plan::{self, GatePlan},
    list::{snapshot, ProposalSummary, State},
    EntrySource, UntrustedText,
};
use fid_bus::error::BusError;
use fid_journal::branch::BranchName;
use fid_journal_cmd::BranchSource;
use fid_profile::ProfileDoc;
use fid_shell::theme::l10n::UntrustedText as Label;
use fid_shell::{
    DockArea, DockError, JournalHeadEvent, MessageId, PanelDecl, PanelHost, PanelId, PanelUi, UiStyleToken as Style,
};
use fid_types::PrincipalKind;
use std::{
    cell::RefCell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub(crate) fn plain(s: impl AsRef<str>) -> Label {
    Label::from_content(s)
}
pub(crate) fn quoted(s: &UntrustedText) -> Label {
    let escaped = s.as_untrusted().replace('\\', "\\\\").replace('"', "\\\"");
    plain(format!("\"{escaped}\""))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Commands,
    Semantic,
    Results,
    Visual,
}
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub layers: Option<crate::diff::show::ProposalDetail>,
    pub tab: Tab,
    pub summary: ProposalSummary,
    pub header: Option<ProposalHeader>,
    pub plan: GatePlan,
    image: Option<(crate::diff::visual::review::Mode, fid_shell::panel::ViewportImage)>,
}
impl Detail {
    pub fn stale(&self) -> bool {
        self.summary.stale
    }
    pub fn render(&self, ui: &mut PanelUi) {
        ui.with_scope("detail", |ui| {
            if let Some(header) = &self.header {
                header.render(ui);
            }
            for (tab, name) in [
                (Tab::Commands, "Commands"),
                (Tab::Semantic, "Semantic"),
                (Tab::Results, "Results"),
                (Tab::Visual, "Visual"),
            ] {
                ui.button(name, plain(name), None, if self.tab == tab { "selected" } else { "enabled" });
            }
            if let Some(d) = &self.layers {
                let layer = match self.tab {
                    Tab::Commands => d.commands.clone(),
                    Tab::Semantic => vec![d.semantic.clone()],
                    Tab::Results => d.results.clone(),
                    Tab::Visual => {
                        visual::display(ui, self.image.as_ref());
                        vec![]
                    }
                };
                for (i, row) in layer.iter().enumerate() {
                    if let Ok(bytes) = fid_canon::to_canonical_bytes(row) {
                        let text = String::from_utf8_lossy(&bytes);
                        ui.text(&format!("row{i}"), plain(text), Style::AgentText, Style::AgentSurface);
                    }
                }
            } else {
                ui.text("missing", plain("Diff unavailable"), Style::StatusStale, Style::SurfaceBase);
            }
            if self.stale() {
                ui.status_chip("stale", "!", plain("target moved"), Style::StatusStale, Style::SurfaceBase);
                ui.button("re_execute", plain("Re-execute"), None, "enabled");
            }
            for chip in chips::chips(&self.summary, &self.plan) {
                chip.render(ui);
            }
        });
    }
}

pub struct InboxPanel {
    branches: Arc<dyn BranchSource>,
    entries: Arc<dyn EntrySource>,
    target: BranchName,
    pub working: BranchName,
    rows: Vec<ProposalSummary>,
    detail: Option<Detail>,
    visual: Option<visual::Visual>,
    error: Option<ActionError>,
    refreshed: Option<Instant>,
}
impl InboxPanel {
    pub fn new(branches: Arc<dyn BranchSource>, entries: Arc<dyn EntrySource>, target: BranchName) -> Self {
        Self {
            branches,
            entries,
            working: target.clone(),
            target,
            rows: vec![],
            detail: None,
            visual: None,
            error: None,
            refreshed: None,
        }
    }
    pub fn rows(&self) -> &[ProposalSummary] {
        &self.rows
    }
    pub fn select_tab(&mut self, tab: Tab) {
        if let Some(detail) = &mut self.detail {
            detail.tab = tab;
        }
    }
    pub fn detail(&self) -> Option<&Detail> {
        self.detail.as_ref()
    }
    pub fn error(&self) -> Option<&ActionError> {
        self.error.as_ref()
    }

    pub fn refresh(&mut self) -> Result<(), BusError> {
        let table = self.branches.branches()?;
        let mut rows = snapshot(&table, self.entries.as_ref(), self.target.as_str())?;
        rows.retain(|p| p.state == State::Open);
        if let Some(current) = self.detail.as_mut() {
            if let Some(updated) = rows.iter().find(|p| {
                p.id == current.summary.id && p.head == current.summary.head && p.protected == current.summary.protected
            }) {
                if current.summary.target_head != updated.target_head
                    || current.summary.branch_head != updated.branch_head
                {
                    current.image = None;
                    current.layers = crate::diff::show::show(&table, self.entries.as_ref(), &rows, &updated.id).ok();
                }
                current.summary = updated.clone();
            } else {
                self.detail = None;
            }
        }
        self.rows = rows;
        self.refreshed = Some(Instant::now());
        Ok(())
    }

    /// Subscribe this method to the shell's branch creation and head-moved events.
    pub fn on_head_event(&mut self, _event: &JournalHeadEvent) -> Result<(), BusError> {
        self.refreshed = None;
        self.refresh()
    }
    pub fn select(
        &mut self,
        id: &str,
        profile: &ProfileDoc,
        principal: PrincipalKind,
        provider: bool,
        header: Option<ProposalHeader>,
    ) -> ResultOf<()> {
        let p = self.rows.iter().find(|p| p.id == id).ok_or(ActionError::Unavailable("UnknownProposal"))?;
        let plan = plan::plan(profile, p.protected, p.command_count, principal, provider);
        let table = self.branches.branches().map_err(|_| ActionError::Unavailable("JournalUnavailable"))?;
        let layers = crate::diff::show::show(&table, self.entries.as_ref(), &self.rows, id).ok();
        let header = header.or_else(|| layers.as_ref().and_then(|d| ProposalHeader::from_show_brief(&d.header).ok()));
        self.detail = Some(Detail { summary: p.clone(), header, plan, layers, tab: Tab::Commands, image: None });
        self.error = None;
        Ok(())
    }

    /// Invoke only CORE's re-execution command. A successful submission alone never clears stale.
    pub fn re_execute(&mut self, bus: &mut fid_shell::ShellBus) -> ResultOf<fid_surface::Envelope> {
        self.refresh().map_err(|_| ActionError::Unavailable("JournalUnavailable"))?;
        let p = self.detail.as_ref().ok_or(ActionError::Unavailable("reviewed head changed"))?;
        let reply = crate::stale::re_execute(bus, &p.summary).map_err(ActionError::Unavailable)?;
        if let Some(error) = reply.error {
            let failed = ActionError::Failed(error.message);
            self.error = Some(failed.clone());
            return Err(failed);
        }
        self.refreshed = None;
        Ok(reply)
    }
    pub fn click(&mut self, kind: Kind, reviewer: &mut Reviewer<'_>) -> ResultOf<()> {
        let result = self.activate(kind, reviewer);
        self.error = result.as_ref().err().cloned();
        result
    }
    fn activate(&mut self, kind: Kind, reviewer: &mut Reviewer<'_>) -> ResultOf<()> {
        self.refresh().map_err(|_| ActionError::Unavailable("JournalUnavailable"))?;
        let d = self.detail.as_mut().ok_or(ActionError::Unavailable("reviewed head changed"))?;
        let p = &d.summary;
        match kind {
            Kind::Explain => {
                if d.header.is_none() {
                    d.header = Some(
                        ProposalHeader::load(reviewer.bus, &p.branch)
                            .map_err(|_| ActionError::Unavailable("brief unavailable"))?,
                    );
                }
                if let Some(header) = &mut d.header {
                    header.explain();
                }
            }
            Kind::Edit => reviewer.edit(p, &mut self.working)?,
            Kind::Reject | Kind::Apply | Kind::ApplyAndNext => {
                let next = self.rows.iter().skip_while(|row| row.id != p.id).nth(1).map(|row| row.id.clone());
                if kind == Kind::Reject {
                    reviewer.reject(p)?;
                } else {
                    reviewer.apply(p)?;
                }
                self.detail = None;
                self.refresh().map_err(|_| ActionError::Unavailable("JournalUnavailable"))?;
                if kind == Kind::ApplyAndNext {
                    if let Some(id) = next.filter(|id| self.rows.iter().any(|p| &p.id == id)) {
                        self.select(
                            &id,
                            reviewer.profile,
                            reviewer.bus.principal_kind(),
                            reviewer.provider.is_some(),
                            None,
                        )?;
                    }
                }
            }
        }
        Ok(())
    }
    pub fn render(&mut self, ui: &mut PanelUi) {
        if self.refreshed.is_none_or(|at| at.elapsed() >= Duration::from_millis(250)) && self.refresh().is_err() {
            ui.text("unavailable", plain("JournalUnavailable"), Style::StatusStale, Style::SurfaceRaised);
            return;
        }
        ui.tree("proposals", plain("Proposals"), "open", |ui| {
            for p in &self.rows {
                ui.with_scope(&p.id, |ui| {
                    let label = quoted(&UntrustedText::new(p.branch.to_string()));
                    ui.tree_item(
                        "proposal",
                        label,
                        p.state.as_str(),
                        self.detail.as_ref().is_some_and(|d| d.summary.id == p.id),
                    );
                    if let Some(span) = &p.span {
                        ui.text("span", quoted(span), Style::AgentText, Style::AgentSurface);
                    }
                    ui.text("client", quoted(&p.author.client_id), Style::AgentText, Style::AgentSurface);
                    ui.text("model", quoted(&p.author.declared_model), Style::AgentText, Style::AgentSurface);
                    let classes = p.classes.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(", ");
                    ui.text(
                        "summary",
                        plain(format!("{} · {classes} · {} · {}", p.command_count, p.created_at, p.base_head)),
                        Style::TextSecondary,
                        Style::SurfaceBase,
                    );
                    if p.stale {
                        ui.status_chip("stale", "!", plain("target moved"), Style::StatusStale, Style::SurfaceBase);
                    }
                });
            }
        });
        if let Some(d) = &mut self.detail {
            if d.tab == Tab::Visual && d.image.is_none() {
                if let (Some(visual), Some(layers)) = (&mut self.visual, &d.layers) {
                    d.image = visual.render(&layers.visual).ok();
                }
            }
            d.render(ui);
        }
        if let Some(e) = &self.error {
            ui.status_chip(
                "error",
                "!",
                quoted(&UntrustedText::new(e.message().into())),
                Style::StatusNonconforms,
                Style::SurfaceRaised,
            );
        }
    }
    pub fn mount(self, host: &mut dyn PanelHost) -> Result<Rc<RefCell<Self>>, DockError> {
        let id = PanelId::parse("view.inbox")?;
        let handle = Rc::new(RefCell::new(self));
        let render = Rc::clone(&handle);
        host.register(PanelDecl {
            id: id.clone(),
            title: MessageId::parse("panel.inbox")?,
            default_area: DockArea::Right,
            owning_crate: "fid-inbox".into(),
            is_viewport: false,
            redact_in_capture: true,
            render: Box::new(move |ui| {
                if let Ok(mut state) = render.try_borrow_mut() {
                    state.render(ui);
                }
            }),
        })?;
        host.show(&id)?;
        Ok(handle)
    }
}
