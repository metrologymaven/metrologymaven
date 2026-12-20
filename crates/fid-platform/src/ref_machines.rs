//! Bounded reference machine registry and profile checks (PLAT.HW.REFMACH).
use crate::{
    hw_profile::{CpuLevel, GpuClass, HwProfiles},
    matrix,
    os_eol::Date,
    page::escape_cell,
};
use fid_doctor::{
    lookup::{self, Verdict},
    probe::{self, Probed::Known},
};
use serde::Deserialize;
use std::collections::BTreeMap;

pub const MAX_BYTES: usize = 65536;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefMachines {
    pub schema_version: u32,
    pub machines: Vec<Machine>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Change {
    #[serde(deserialize_with = "read_date")]
    pub date: Date,
    pub what: String,
}

fn read_date<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Date, D::Error> {
    Date::parse(&String::deserialize(de)?).ok_or_else(|| serde::de::Error::custom("invalid calendar date"))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub name: String,
    pub profile: String,
    pub hosting: String,
    pub host: String,
    pub instance_type: Option<String>,
    pub cpu_model: String,
    pub cpu_level: String,
    pub cores: u32,
    pub ram_gib: u32,
    pub gpu_model: String,
    pub gpu_class: String,
    pub vram_gib: u32,
    pub storage_free_gib: u32,
    pub display: (u32, u32),
    pub os: String,
    pub os_version: String,
    pub gpu_driver: String,
    pub changes: Vec<Change>,
}

/// A change takes effect on its date. A run that day already reflects it.
pub fn is_comparable(machine: &Machine, a: Date, b: Date) -> bool {
    !machine.changes.iter().any(|c| c.date > a.min(b) && c.date <= a.max(b))
}

fn blank(s: &str) -> bool {
    s.trim().is_empty() || s.chars().any(char::is_control)
}

pub fn parse(bytes: &[u8]) -> Result<RefMachines, String> {
    if bytes.len() > MAX_BYTES {
        return Err("registry exceeds 64 KiB".into());
    }
    let mut reg: RefMachines =
        toml::from_str(std::str::from_utf8(bytes).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    if reg.schema_version != 1 {
        return Err("unsupported registry schema".into());
    }
    let mut names = BTreeMap::new();
    reg.machines.sort_by(|a, b| a.name.cmp(&b.name));
    for m in &reg.machines {
        if names.insert(&m.name, ()).is_some() {
            return Err(format!("DuplicateName {}", m.name));
        }
        if m.hosting == "cloud_rented" && m.instance_type.as_deref().is_none_or(blank) {
            return Err(format!("MissingInstanceType {}", m.name));
        }
        if !matches!(m.hosting.as_str(), "cloud_rented" | "maintainer_owned")
            || [&m.name, &m.host, &m.cpu_model, &m.gpu_model, &m.gpu_driver, &m.profile].iter().any(|v| blank(v))
            || m.instance_type.as_deref().is_some_and(blank)
            || m.changes.iter().any(|c| blank(&c.what))
            || matrix::OsFamily::from_name(&m.os).is_none()
            || matrix::Version::parse(&m.os_version).is_none()
            || [m.cores, m.ram_gib, m.display.0, m.display.1].contains(&0)
        {
            return Err(format!("InvalidMachine {}", m.name));
        }
        m.snapshot()?;
    }
    for profile in ["minimum", "recommended"] {
        if !reg.machines.iter().any(|m| m.profile == profile) {
            return Err(format!("NoMachineForProfile {{ profile: {profile} }}"));
        }
    }
    Ok(reg)
}

impl Machine {
    pub fn snapshot(&self) -> Result<probe::EnvSnapshot, String> {
        let arch = [matrix::Arch::X86_64, matrix::Arch::Aarch64]
            .into_iter()
            .find(|a| CpuLevel::from_name(*a, &self.cpu_level).is_some())
            .and_then(|a| probe::Arch::parse(a.as_str()))
            .ok_or("invalid cpu_level")?;
        let class = GpuClass::from_name(&self.gpu_class).ok_or("invalid gpu_class")?;
        let device = match class {
            GpuClass::Software => "cpu",
            GpuClass::Integrated => "integrated",
            _ => "discrete",
        };
        let gpu = probe::GpuSelection {
            backend: if class == GpuClass::Software { "software" } else { "vulkan" }.into(),
            adapter: Some(self.gpu_model.clone()),
            driver_version: Some(self.gpu_driver.clone()),
            device_type: Some(device.into()),
            vram_gib: Some(self.vram_gib.into()),
            fallback: class == GpuClass::Software,
            fallback_cause: "none".into(),
            reason: String::new(),
        };
        if lookup::gpu_class(&gpu) != lookup::GpuClassFound::Exact(class) {
            return Err("gpu_class inconsistent with VRAM".into());
        }
        let free = self.storage_free_gib.into();
        Ok(probe::EnvSnapshot {
            schema_version: 1,
            arch: Known(arch),
            os: Known(probe::OsInfo { family: self.os.clone(), version: self.os_version.clone() }),
            cpu: Known(probe::CpuInfo {
                model: self.cpu_model.clone(),
                physical_cores: self.cores,
                instruction_set_level: self.cpu_level.clone(),
            }),
            ram: Known(probe::RamInfo { total_gib: self.ram_gib.into(), available_gib: self.ram_gib.into() }),
            storage: Known(vec![probe::VolumeInfo {
                role: probe::VolumeRole::Install,
                free_gib: free,
                total_gib: free,
            }]),
            display: Known(self.display),
            gpu: Known(gpu),
        })
    }
}

impl RefMachines {
    pub fn validate(&self, profiles: &HwProfiles, matrix: &matrix::Matrix) -> Result<(), String> {
        let mut issues = Vec::new();
        for m in &self.machines {
            let a = lookup::assess(&m.snapshot()?, matrix, Some(profiles), matrix::Phase::P1a);
            let v = a.profile(&m.profile).ok_or_else(|| format!("UnknownProfile {}", m.profile))?;
            if v.verdict == Verdict::Indeterminate {
                issues.push(format!("Indeterminate {} {:?}", m.name, v.unknowns));
            }
            for s in &v.shortfalls {
                issues.push(format!(
                    "MachineBelowProfile {{ machine: {}, field: {}, required: {}, found: {} }}",
                    m.name, s.field, s.required, s.found
                ));
            }
        }
        if issues.is_empty() {
            Ok(())
        } else {
            Err(issues.join("\n"))
        }
    }
    pub fn page(&self) -> String {
        let mut out=String::from("# Reference machines\n\nGenerated from `platform/ref-machines.toml`. All specifications and hosts are provisional [unverified]. See the [host rules](host-rules.md).\n\n");
        for m in &self.machines {
            out.push_str("| Property | Value |\n| --- | --- |\n");
            let mut row = |key: &str, value: &str| out.push_str(&format!("| {key} | {} |\n", escape_cell(value)));
            row("Machine", &m.name);
            row("Profile", &m.profile);
            row("Host", &m.host);
            row("Hosting", &m.hosting);
            if let Some(i) = &m.instance_type {
                row("Instance type", i);
            }
            row("CPU", &format!("{} ({} cores, {})", m.cpu_model, m.cores, m.cpu_level));
            row("RAM", &format!("{} GiB", m.ram_gib));
            row("GPU", &format!("{} ({}, {} GiB VRAM)", m.gpu_model, m.gpu_class, m.vram_gib));
            row("Driver", &m.gpu_driver);
            row("OS", &format!("{} {}", m.os, m.os_version));
            row("Free storage", &format!("{} GiB", m.storage_free_gib));
            row("Display", &format!("{} × {}", m.display.0, m.display.1));
            for c in &m.changes {
                row("Changed", &format!("{} {}", c.date, c.what));
            }
            out.push('\n');
        }
        out.trim_end().to_owned() + "\n"
    }
}
