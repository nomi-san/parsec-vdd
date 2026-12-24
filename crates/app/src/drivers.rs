//! The drivers: which one the app adds displays on, as `vdd` picks it, and
//! what adding one comes to now.

use vdd_core::{DeviceState, Driver, DriverKind, Error, keeper, settings};

use crate::home::{Action, Adder};
use crate::i18n::{t, t1};

pub fn driver(kind: DriverKind) -> Box<dyn Driver> {
    match kind {
        DriverKind::Parsec => Box::new(vdd_core::parsec::Parsec),
        DriverKind::Idd => Box::new(parsec_idd::Idd),
    }
}

pub fn installed(kind: DriverKind) -> bool {
    driver(kind).status().state != DeviceState::NotInstalled
}

/// Parsec VDD is installed and something keeps its displays alive: the
/// service, where it runs.
pub fn parsec_kept() -> bool {
    installed(DriverKind::Parsec) && keeper::running()
}

/// The driver new displays go on: the one a person chose, else our own,
/// unless it isn't installed and Parsec VDD can take them.
pub fn preferred() -> DriverKind {
    DriverKind::for_new(
        settings::preferred_driver(),
        installed(DriverKind::Idd),
        parsec_kept(),
    )
}

/// What adding a display on a driver comes to now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Adding {
    /// It adds one; a driver that then refuses says why.
    #[default]
    Ready,
    /// Parsec VDD with nothing keeping its displays, where one added would be
    /// gone in a second: greyed out, with the reason.
    NoService,
    /// The same, with the app installed where a service may run from: the app
    /// installs the service.
    Service,
    /// Our own driver isn't installed: the app installs it.
    Install,
    /// Our own driver is older than the app, which can't speak to it: the
    /// app updates it, the same way it installs it.
    Update,
    /// The app is installing what it needs, and Windows may be asking about it:
    /// greyed out until that's done.
    Installing,
}

impl Adding {
    /// On `kind`, installed or not and `outdated` or not, with Parsec VDD's
    /// displays kept or not, and the app `servable`, where the service may run
    /// its `vdd.exe`.
    pub fn of(
        kind: DriverKind,
        installed: bool,
        kept: bool,
        outdated: bool,
        servable: bool,
    ) -> Self {
        match kind {
            DriverKind::Idd if !installed => Self::Install,
            DriverKind::Idd if outdated => Self::Update,
            DriverKind::Parsec if installed && !kept && servable => Self::Service,
            DriverKind::Parsec if installed && !kept => Self::NoService,
            // Parsec VDD not installed says so when asked, as v1 did.
            _ => Self::Ready,
        }
    }

    /// The same on `kind` while the app is `installing` for a driver. Ours has
    /// its device before Windows asks about its driver, and would look ready.
    pub fn amid(self, installing: Option<DriverKind>, kind: DriverKind) -> Self {
        if installing == Some(kind) {
            Self::Installing
        } else {
            self
        }
    }

    /// The add button for it, and the empty page's hint.
    pub fn adder(self) -> Adder {
        let (words, action, hint) = match self {
            Self::Ready => (
                "t_add_display",
                Some(Action::Add),
                "t_hint_add_display_first",
            ),
            Self::NoService => ("t_add_display", None, "t_parsec_needs_service"),
            Self::Service => (
                "t_install_service",
                Some(Action::InstallService),
                "t_parsec_needs_service",
            ),
            Self::Install => (
                "t_install_driver",
                Some(Action::InstallDriver),
                "t_msg_please_install_driver",
            ),
            Self::Update => (
                "t_update_driver",
                Some(Action::InstallDriver),
                "t_msg_driver_outdated",
            ),
            Self::Installing => ("t_installing", None, "t_hint_installing"),
        };
        Adder {
            words,
            action,
            // Greyed out, the hint is also why.
            why_not: action.is_none().then_some(hint),
            hint: hint.into(),
        }
    }
}

pub fn adding(kind: DriverKind, installing: Option<DriverKind>) -> Adding {
    let installed = installed(kind);
    let outdated = kind == DriverKind::Idd && installed && parsec_idd::outdated();
    Adding::of(kind, installed, keeper::running(), outdated, servable()).amid(installing, kind)
}

/// The app runs from where only administrators may change it, as the setup
/// installs it: the service may run the `vdd.exe` beside it. Never a portable
/// folder, which ordinary users can change.
pub fn servable() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let exe = exe.to_string_lossy().to_ascii_lowercase();
    ["ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .any(|root| {
            exe.starts_with(&format!(
                "{}\\",
                root.to_string_lossy().to_ascii_lowercase()
            ))
        })
}

/// How the drivers stand, as far as the tray's menu shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Standing {
    /// What adding comes to, on the driver new displays go on.
    pub adding: Adding,
    /// Something restores displays: the service, for Parsec VDD's; our own
    /// driver, for its own.
    pub restores: bool,
    /// Something runs the fallback display: the service for Parsec VDD's, the
    /// app for our own driver's.
    pub falls_back: bool,
}

/// `installing`: the driver the app is installing for, if it is.
pub fn standing(installing: Option<DriverKind>) -> Standing {
    let ours = installed(DriverKind::Idd);
    let parsec = installed(DriverKind::Parsec);
    let kept = keeper::running();
    let preferred = DriverKind::for_new(settings::preferred_driver(), ours, parsec && kept);
    let there = match preferred {
        DriverKind::Idd => ours,
        DriverKind::Parsec => parsec,
    };
    let outdated = preferred == DriverKind::Idd && ours && parsec_idd::outdated();
    Standing {
        adding: Adding::of(preferred, there, kept, outdated, servable())
            .amid(installing, preferred),
        restores: (parsec && kept) || ours,
        falls_back: (parsec && kept) || (preferred == DriverKind::Idd && ours),
    }
}

/// v1's words for a driver's error.
pub fn message(driver: &dyn Driver, error: &Error, adding: bool) -> String {
    match error {
        Error::NotInstalled => t("t_msg_please_install_driver"),
        Error::NotOk(DeviceState::RestartRequired) => t("t_msg_must_restart_pc"),
        Error::NotOk(DeviceState::Disabled) => {
            t1("t_msg_driver_is_disabled", driver.adapter_name())
        }
        Error::NotOk(state) => t1("t_msg_driver_status_not_ok", state),
        Error::Open => t("t_msg_failed_to_obtain_handle"),
        Error::NoKeeper => t("t_parsec_needs_service"),
        Error::Outdated => t("t_msg_driver_outdated"),
        Error::Full(limit) => t1("t_msg_exceeded_display_limit", limit),
        Error::NoDesktop => t("t_msg_no_desktop"),
        Error::Failed(_) if adding => t("t_msg_failed_to_add_display"),
        Error::Failed(_) => t("t_msg_failed_to_remove_display"),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::Adding;
    use vdd_core::DriverKind::{Idd, Parsec};

    #[test]
    fn says_what_adding_comes_to() {
        // Ours: there, to install or to update; who keeps Parsec VDD's is
        // nothing to it.
        assert_eq!(Adding::of(Idd, true, false, false, false), Adding::Ready);
        assert_eq!(Adding::of(Idd, false, true, false, false), Adding::Install);
        assert_eq!(Adding::of(Idd, true, false, true, false), Adding::Update);
        assert_eq!(
            Adding::of(Idd, false, false, true, false),
            Adding::Install,
            "missing first"
        );
        // Parsec VDD: only with its displays kept; missing, it says so itself.
        assert_eq!(Adding::of(Parsec, true, true, false, false), Adding::Ready);
        assert_eq!(
            Adding::of(Parsec, true, false, false, false),
            Adding::NoService
        );
        // Installed in Program Files, the app installs the service; ours is
        // nothing to it.
        assert_eq!(
            Adding::of(Parsec, true, false, false, true),
            Adding::Service
        );
        assert_eq!(Adding::of(Parsec, true, true, false, true), Adding::Ready);
        assert_eq!(Adding::of(Idd, true, false, false, true), Adding::Ready);
        assert_eq!(
            Adding::of(Parsec, false, false, false, false),
            Adding::Ready
        );
        assert_eq!(
            Adding::of(Parsec, true, true, true, false),
            Adding::Ready,
            "ours alone is updated"
        );
    }

    #[test]
    fn waits_for_what_is_being_installed() {
        // Ours has a device already, and Windows is still asking.
        let ours = Adding::of(Idd, true, false, false, false);
        assert_eq!(ours.amid(Some(Idd), Idd), Adding::Installing);
        assert_eq!(ours.amid(None, Idd), Adding::Ready);
        // The service, for Parsec VDD, holds up nothing of ours.
        assert_eq!(ours.amid(Some(Parsec), Idd), Adding::Ready);
        assert_eq!(
            Adding::Service.amid(Some(Parsec), Parsec),
            Adding::Installing
        );
    }
}
