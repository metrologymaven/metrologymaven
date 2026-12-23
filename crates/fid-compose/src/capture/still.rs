//! `capture.take_screenshot@1` (`VIZ.CAPTURE.SHOT`): one picture of a viewport or saved view,
//! stored as PNG with a manifest that binds it to everything it shows.
use super::{allowed, bad, digest_name, missing, storage, Args, Refusal, Shared, DOMAIN, OPERATION};
use fid_bus::handler::{
    Event, EventType, ExecCaps, Handler, HandlerCtx, HandlerError, HandlerOutcome, StateView, ValidParams,
};
use fid_canon::{to_canonical_bytes, CValue as V};
use fid_capture::{
    rec::policy::MediaKind,
    shot::{self, Background, Format, ShotError},
};
use fid_geo_cmd::scan_def::{obj, text};
use fid_geo_ooc::ChunkStore;
use fid_overlay::cmap::hollow::HOLLOWS;
use fid_render::{headless::Renderer, shade::real::Look};
use fid_types::Digest;
use fid_view_defs::capture::TAKE_SCREENSHOT;
use std::collections::BTreeMap;

pub(super) struct Screenshot(pub(super) Shared);

impl Screenshot {
    fn run(
        &self,
        state: &dyn StateView,
        params: &V,
        ctx: &HandlerCtx,
        dry_run: bool,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        let args = Args::of(params)?;
        allowed(&self.0.policy, MediaKind::Screenshot)?;
        let size = [args.size("width")?, args.size("height")?];
        if !size.iter().all(|v| shot::SIDE_PX.contains(v)) {
            return Err(bad("SizeExceedsAdapterLimit").into());
        }
        let background = Background::parse(args.text("background")?.unwrap_or("theme"));
        let mut format = Format {
            width: size[0],
            height: size[1],
            background: background.ok_or_else(|| bad("bad background"))?,
            supersample: args.count("supersample")?.unwrap_or(1),
            look: args.look()?,
            hollows: HOLLOWS,
            contact_shadow: args.contact_shadow(false)?,
        };
        let all_colours = args.all_colours(format.look)?;
        let none = BTreeMap::new();
        let overlays = match args.0.get("overlays") {
            None => Args(&none),
            Some(v) => Args::of(v)?,
        };
        let with = [overlays.flag("legend")?, overlays.flag("labels")?];
        let name = args.text("view")?.unwrap_or("main");
        let store = self.0.views(state)?;
        let looks = self.0.named(&[name], &store)?;
        let mut read = None;
        let mut subject = self.0.subject(args.text("field")?, &looks, with, state, ctx, &mut read)?;
        let facing = subject.find_corner(name, read.as_ref(), &|| ctx.cancel().is_cancelled())?;
        drop(read);
        if format.look == Look::Realistic {
            subject.realistic(all_colours)?;
        }
        if args.flag("mark_below_nominal")? {
            subject.mark_below()?;
        }
        if name.starts_with("fit:") {
            subject.look_for_strays();
        }
        let mut view = self.0.view(name, &store, std::slice::from_ref(&subject), size, false)?;
        format.background = super::background(args.text("background")?, subject.mapped)?;
        format.contact_shadow = args.contact_shadow(subject.mapped)?;
        if format.look == Look::Realistic {
            subject.realistic_in(std::slice::from_ref(&view), &format)?;
        }
        subject.place_labels(&view, Some(&super::label_set::key_of(&store, name)?))?;
        // After the labels, whose lines a picture cannot do without.
        let direction = facing.map(|f| subject.tell_corner(&f, &view)).transpose()?.flatten();
        subject.backs_in(std::slice::from_ref(&view), &|| ctx.cancel().is_cancelled())?;
        if !name.starts_with("fit:") {
            // The panel has all its lines now.
            subject.look_behind_panel(std::slice::from_ref(&view))?;
        }
        subject.has_to_be_seen(std::slice::from_ref(&view), None, &|| ctx.cancel().is_cancelled())?;
        subject.bind(&mut view)?;
        format.supersample = format.supersample.max(subject.supersample(&view, format.look)?);
        let notes = super::notes_of([&subject]);
        if dry_run {
            return Ok((vec![super::planned(TAKE_SCREENSHOT, notes)?], None));
        }
        let host = self.0.scan.as_ref().ok_or_else(|| missing("no project store"))?;
        subject.enlarge_points(format.supersample);
        let over = subject.scene.meshes.len();
        subject.draw_legend(&view)?;
        let mut renderer = Renderer::new(false).map_err(|e| Refusal::from(ShotError::Render(e)))?;
        let still = shot::still(&mut renderer, &subject.scene, over, &view, format).map_err(Refusal::from)?;
        if !still.shows_parts {
            return Err(missing(&format!("nothing to show: {}", super::EDGE)).into());
        }
        let png = shot::png(&still).map_err(Refusal::from)?;
        let blobs = host.store().blobs();
        let put = |bytes: &[u8]| blobs.put_blob(bytes).map(Digest::from_bytes).map_err(|_| storage("StorageFull"));
        let image = put(&png)?;
        let view_state = view.to_canonical_bytes().map_err(|_| bad("InvalidView"))?;
        let mut about = subject.about;
        about.extend([
            ("format".to_owned(), text("capture-screenshot@1")),
            ("image_digest".to_owned(), text(image.as_str())),
            ("render_sha256".to_owned(), text(still.render.image_sha256.as_str())),
            ("scene_digest".to_owned(), text(still.render.scene_digest.as_str())),
            ("view_digest".to_owned(), text(still.render.view_digest.as_str())),
            ("view".to_owned(), fid_canon::parse(&view_state).map_err(|_| bad("InvalidView"))?),
            ("kernel_manifest".to_owned(), text(&digest_name(&crate::NO_KERNEL_MANIFEST))),
            ("adapter".to_owned(), text(&still.render.adapter)),
            ("tier".to_owned(), text(&format!("{:?}", still.render.tier))),
            ("width".to_owned(), V::Num(size[0].into())),
            ("height".to_owned(), V::Num(size[1].into())),
            ("supersample".to_owned(), V::Num(format.supersample.into())),
        ]);
        about.extend(super::lit(&still));
        let manifest = put(&to_canonical_bytes(&V::Obj(about)).map_err(|_| storage("manifest"))?)?;
        let body = obj([
            ("domain", text(DOMAIN)),
            ("command", text(TAKE_SCREENSHOT)),
            ("image_digest", text(image.as_str())),
            ("manifest_digest", text(manifest.as_str())),
            ("notes", notes.clone()),
            ("blob_refs", V::Arr(vec![text(image.as_str()), text(manifest.as_str())])),
        ]);
        let mut result = BTreeMap::from([
            ("image_digest".to_owned(), text(image.as_str())),
            ("manifest_digest".to_owned(), text(manifest.as_str())),
            ("notes".to_owned(), notes),
            // The clock of the journal. The entry's own time is set when it is committed.
            ("mono_ns".to_owned(), text(&crate::host_time().mono_ns.to_string())),
        ]);
        result.extend(direction.map(|d| ("direction".to_owned(), d)));
        let result = V::Obj(result);
        Ok((vec![Event::new(EventType::new(OPERATION)?, body)], Some(result)))
    }
}

impl Handler for Screenshot {
    fn run(&self, view: &dyn StateView, p: &ValidParams, ctx: &HandlerCtx) -> Result<Vec<Event>, HandlerError> {
        Screenshot::run(self, view, p.value(), ctx, false).map(|(events, _)| events)
    }
    fn run_with_result(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
    ) -> Result<(Vec<Event>, Option<V>), HandlerError> {
        Screenshot::run(self, view, p.value(), ctx, false)
    }
    fn run_extended(
        &self,
        view: &dyn StateView,
        p: &ValidParams,
        ctx: &HandlerCtx,
        caps: &ExecCaps<'_, '_>,
    ) -> Result<HandlerOutcome, HandlerError> {
        let (events, result) = Screenshot::run(self, view, p.value(), ctx, caps.dry_run())?;
        Ok(HandlerOutcome::with_result(events, result))
    }
}
