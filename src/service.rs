use std::ffi::{OsStr, OsString};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows_service::service::{
    ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode, ServiceInfo,
    ServiceStartType, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_service::{define_windows_service, service_dispatcher};

use crate::memory::DEFAULT_AREAS;
use crate::settings::{Priority, Settings};
use crate::state::{self, lock, AutoOptimizer};
use crate::{log, system, REPOSITORY_URL, TITLE};

const SERVICE_TYPE: ServiceType = ServiceType::OWN_PROCESS;

define_windows_service!(ffi_service_main, service_main);

/// Entry point for `/Service` (called by the Service Control Manager).
pub fn run() {
    if let Err(e) = service_dispatcher::start(TITLE, ffi_service_main) {
        log::error(&format!("Service dispatcher failed: {e}"));
    }
}

fn service_main(_arguments: Vec<OsString>) {
    if let Err(e) = run_service() {
        log::error(&format!("Service failed: {e}"));
    }
}

fn run_service() -> windows_service::Result<()> {
    let (stop_tx, stop_rx) = mpsc::channel();
    let handler = service_control_handler::register(TITLE, move |control| match control {
        ServiceControl::Stop | ServiceControl::Shutdown => {
            let _ = stop_tx.send(());
            ServiceControlHandlerResult::NoError
        }
        ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
        _ => ServiceControlHandlerResult::NotImplemented,
    })?;

    let status = |state, accept| ServiceStatus {
        service_type: SERVICE_TYPE,
        current_state: state,
        controls_accepted: accept,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    };
    handler.set_service_status(status(ServiceState::Running, ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN))?;

    let mut auto = AutoOptimizer::new(Instant::now());
    loop {
        // Reload so changes made in the app apply without restarting the service.
        let settings = Settings::load();
        *lock(&state::get().settings) = settings.clone();
        system::set_priority(settings.run_on_priority);
        state::refresh_memory();
        auto.tick(&settings);
        if stop_rx.recv_timeout(Duration::from_secs(15)) != Err(mpsc::RecvTimeoutError::Timeout) {
            break;
        }
    }

    handler.set_service_status(status(ServiceState::Stopped, ServiceControlAccept::empty()))
}

pub fn install() -> windows_service::Result<()> {
    uninstall()?;
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE)?;
    let info = ServiceInfo {
        name: OsString::from(TITLE),
        display_name: OsString::from(TITLE),
        service_type: SERVICE_TYPE,
        start_type: ServiceStartType::AutoStart,
        error_control: ServiceErrorControl::Normal,
        executable_path: system::exe_path(),
        launch_arguments: vec![OsString::from("/Service")],
        dependencies: vec![],
        account_name: None, // LocalSystem
        account_password: None,
    };
    let service = manager.create_service(&info, ServiceAccess::CHANGE_CONFIG | ServiceAccess::START)?;
    service.set_description(REPOSITORY_URL)?;
    service.set_delayed_auto_start(true)?;

    // Recommended settings for service mode (same as the C# installer).
    let mut settings = Settings::load();
    if settings.auto_optimization_interval_minutes == 0 {
        settings.auto_optimization_interval_minutes = 24 * 60;
    }
    if settings.auto_optimization_memory_usage == 0 {
        settings.auto_optimization_memory_usage = 10;
    }
    settings.memory_areas = DEFAULT_AREAS;
    settings.run_on_priority = Priority::Low;
    settings.run_on_startup = false;
    settings.show_optimization_notifications = false;
    settings.save();
    system::run_on_startup(false);

    service.start(&[] as &[&OsStr])?;
    log::info(&format!("{TITLE} service installed"));
    Ok(())
}

pub fn uninstall() -> windows_service::Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)?;
    let Ok(service) = manager.open_service(TITLE, ServiceAccess::QUERY_STATUS | ServiceAccess::STOP | ServiceAccess::DELETE) else {
        return Ok(()); // not installed
    };
    if service.query_status()?.current_state != ServiceState::Stopped {
        let _ = service.stop();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline && service.query_status()?.current_state != ServiceState::Stopped {
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    service.delete()?;
    log::info(&format!("{TITLE} service uninstalled"));
    Ok(())
}
