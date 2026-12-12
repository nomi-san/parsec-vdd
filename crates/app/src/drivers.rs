//! The drivers, and which one the app adds displays on, as `vdd` picks it.

use vdd_core::{DeviceState, Driver, DriverKind, Error, settings};

use crate::i18n::{t, t1};

pub fn driver(kind: DriverKind) -> Box<dyn Driver> {
    match kind {
        DriverKind::Parsec => Box::new(vdd_core::parsec::Parsec),
        DriverKind::Lowlat => Box::new(vdd_lowlat::Lowlat::new()),
    }
}

pub fn installed(kind: DriverKind) -> bool {
    driver(kind).status().state != DeviceState::NotInstalled
}

/// The preferred driver, else the only one installed, else Parsec VDD.
pub fn preferred() -> DriverKind {
    settings::preferred_driver().unwrap_or_else(|| {
        if !installed(DriverKind::Parsec) && installed(DriverKind::Lowlat) {
            DriverKind::Lowlat
        } else {
            DriverKind::Parsec
        }
    })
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
        Error::Full(limit) => t1("t_msg_exceeded_display_limit", limit),
        Error::Failed(_) if adding => t("t_msg_failed_to_add_display"),
        Error::Failed(_) => t("t_msg_failed_to_remove_display"),
        other => other.to_string(),
    }
}
