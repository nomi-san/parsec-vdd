//! The drivers: which one the app adds displays on, as `vdd` picks it, and
//! what adding one comes to now.

use vdd_core::{DeviceState, Driver, DriverKind, Error, keeper, settings};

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
    /// Our own driver isn't installed: the app installs it.
    Install,
    /// Our own driver is older than the app, which can't speak to it: the
    /// app updates it, the same way it installs it.
    Update,
}

impl Adding {
    /// On `kind`, installed or not and `outdated` or not, with Parsec VDD's
    /// displays kept or not.
    pub fn of(kind: DriverKind, installed: bool, kept: bool, outdated: bool) -> Self {
        match kind {
            DriverKind::Idd if !installed => Self::Install,
            DriverKind::Idd if outdated => Self::Update,
            DriverKind::Parsec if installed && !kept => Self::NoService,
            // Parsec VDD not installed says so when asked, as v1 did.
            _ => Self::Ready,
        }
    }
}

pub fn adding(kind: DriverKind) -> Adding {
    let installed = installed(kind);
    let outdated = kind == DriverKind::Idd && installed && parsec_idd::outdated();
    Adding::of(kind, installed, keeper::running(), outdated)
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

pub fn standing() -> Standing {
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
        adding: Adding::of(preferred, there, kept, outdated),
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
        assert_eq!(Adding::of(Idd, true, false, false), Adding::Ready);
        assert_eq!(Adding::of(Idd, false, true, false), Adding::Install);
        assert_eq!(Adding::of(Idd, true, false, true), Adding::Update);
        assert_eq!(
            Adding::of(Idd, false, false, true),
            Adding::Install,
            "missing first"
        );
        // Parsec VDD: only with its displays kept; missing, it says so itself.
        assert_eq!(Adding::of(Parsec, true, true, false), Adding::Ready);
        assert_eq!(Adding::of(Parsec, true, false, false), Adding::NoService);
        assert_eq!(Adding::of(Parsec, false, false, false), Adding::Ready);
        assert_eq!(
            Adding::of(Parsec, true, true, true),
            Adding::Ready,
            "ours alone is updated"
        );
    }
}
