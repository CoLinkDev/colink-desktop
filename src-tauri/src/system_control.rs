use std::{
    io,
    net::{Ipv4Addr, SocketAddrV4, UdpSocket},
    process::{Command, Stdio},
};

use if_addrs::{get_if_addrs, IfAddr};

#[cfg(windows)]
use crate::gsmtc_service::{optional_object, with_manager};
use crate::protocol::{is_valid_wake_on_lan_mac, SystemControlAction, SystemControlResultPayload};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemControlExecution {
    Executed,
    Ignored,
}

pub fn can_schedule_system_control_action(action: SystemControlAction) -> bool {
    match action {
        SystemControlAction::Play
        | SystemControlAction::Pause
        | SystemControlAction::Next
        | SystemControlAction::Previous
        | SystemControlAction::SetVolume
        | SystemControlAction::Mute
        | SystemControlAction::DisplayOff
        | SystemControlAction::DisplayOn => cfg!(any(windows, target_os = "macos")),
        SystemControlAction::Sleep
        | SystemControlAction::Shutdown
        | SystemControlAction::Lock => {
            cfg!(any(target_os = "windows", target_os = "macos", unix))
        }
        SystemControlAction::CancelPower | SystemControlAction::WakeOnLan => true,
    }
}

pub fn execute_system_control(
    action: SystemControlAction,
    volume: Option<i32>,
    target_mac: Option<&str>,
) -> io::Result<SystemControlExecution> {
    if !action.accepts_volume(volume) || !action.accepts_target_mac(target_mac) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid system control payload",
        ));
    }

    match action {
        SystemControlAction::CancelPower => return Ok(SystemControlExecution::Ignored),
        SystemControlAction::Play
        | SystemControlAction::Pause
        | SystemControlAction::Next
        | SystemControlAction::Previous => return execute_media_control(action),
        SystemControlAction::SetVolume => {
            return set_system_volume(volume.expect("validated set-volume payload"));
        }
        SystemControlAction::Mute => return set_system_volume(0),
        SystemControlAction::WakeOnLan => {
            return send_wake_on_lan_packet(target_mac.expect("validated wake-on-lan payload"));
        }
        SystemControlAction::DisplayOff | SystemControlAction::DisplayOn => {
            return execute_display_control(action);
        }
        SystemControlAction::Sleep | SystemControlAction::Shutdown | SystemControlAction::Lock => {}
    }

    #[cfg(target_os = "windows")]
    if action == SystemControlAction::Sleep {
        return suspend_windows().map(|_| SystemControlExecution::Executed);
    }

    #[cfg(target_os = "macos")]
    if action == SystemControlAction::Lock {
        return lock_macos_screen().map(|_| SystemControlExecution::Executed);
    }

    let mut command = system_command(action);
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| SystemControlExecution::Executed)
}

fn send_wake_on_lan_packet(target_mac: &str) -> io::Result<SystemControlExecution> {
    let packet = wake_on_lan_magic_packet(target_mac).expect("validated wake-on-lan MAC address");
    let destinations = wake_on_lan_broadcast_addresses()?;
    if destinations.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotConnected,
            "no active IPv4 broadcast interface",
        ));
    }

    let socket = UdpSocket::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;

    let mut sent = false;
    let mut last_error = None;
    for destination in destinations {
        match socket.send_to(&packet, SocketAddrV4::new(destination, 9)) {
            Ok(_) => sent = true,
            Err(error) => last_error = Some(error),
        }
    }
    if sent {
        Ok(SystemControlExecution::Executed)
    } else {
        Err(last_error.unwrap_or_else(|| {
            io::Error::other("failed to send Wake-on-LAN packet")
        }))
    }
}

fn wake_on_lan_broadcast_addresses() -> io::Result<Vec<Ipv4Addr>> {
    let mut addresses = get_if_addrs()?
        .into_iter()
        .filter(|interface| {
            interface.is_oper_up() && !interface.is_loopback() && !interface.is_p2p()
        })
        .filter_map(|interface| match interface.addr {
            IfAddr::V4(address) if !address.ip.is_unspecified() && !address.ip.is_link_local() => {
                address.broadcast
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    addresses.sort_unstable();
    addresses.dedup();
    Ok(addresses)
}

fn wake_on_lan_magic_packet(target_mac: &str) -> Option<[u8; 102]> {
    if !is_valid_wake_on_lan_mac(target_mac) {
        return None;
    }
    let mut mac = [0u8; 6];
    for (index, part) in target_mac.split(':').enumerate() {
        mac[index] = u8::from_str_radix(part, 16).ok()?;
    }
    let mut packet = [0xff; 102];
    for index in 0..16 {
        let start = 6 + (index * mac.len());
        packet[start..start + mac.len()].copy_from_slice(&mac);
    }
    Some(packet)
}

#[cfg(windows)]
fn execute_display_control(
    action: SystemControlAction,
) -> io::Result<SystemControlExecution> {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        System::Power::{SetThreadExecutionState, ES_DISPLAY_REQUIRED},
        UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SC_MONITORPOWER, SMTO_ABORTIFHUNG,
            WM_SYSCOMMAND,
        },
    };

    const DISPLAY_POWER_OFF: isize = 2;
    const DISPLAY_MESSAGE_TIMEOUT_MS: u32 = 1_000;

    let executed = match action {
        SystemControlAction::DisplayOff => {
            let mut message_result = 0usize;
            unsafe {
                SendMessageTimeoutW(
                    HWND_BROADCAST,
                    WM_SYSCOMMAND,
                    WPARAM(SC_MONITORPOWER as usize),
                    LPARAM(DISPLAY_POWER_OFF),
                    SMTO_ABORTIFHUNG,
                    DISPLAY_MESSAGE_TIMEOUT_MS,
                    Some(&mut message_result),
                )
            }
            .0 != 0
        }
        SystemControlAction::DisplayOn => {
            unsafe { SetThreadExecutionState(ES_DISPLAY_REQUIRED) }.0 != 0
        }
        _ => unreachable!("only display actions reach this function"),
    };

    Ok(if executed {
        SystemControlExecution::Executed
    } else {
        SystemControlExecution::Ignored
    })
}

#[cfg(target_os = "macos")]
fn execute_display_control(
    action: SystemControlAction,
) -> io::Result<SystemControlExecution> {
    let mut command = match action {
        SystemControlAction::DisplayOff => {
            let mut command = Command::new("/usr/bin/pmset");
            command.arg("displaysleepnow");
            command
        }
        // A user-activity assertion wakes the display like a key press would.
        SystemControlAction::DisplayOn => {
            let mut command = Command::new("/usr/bin/caffeinate");
            command.args(["-u", "-t", "1"]);
            command
        }
        _ => unreachable!("only display actions reach this function"),
    };
    let status = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(if status.success() {
        SystemControlExecution::Executed
    } else {
        SystemControlExecution::Ignored
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn execute_display_control(
    _action: SystemControlAction,
) -> io::Result<SystemControlExecution> {
    Ok(SystemControlExecution::Ignored)
}

pub fn query_system_control(fields: &[String]) -> io::Result<SystemControlResultPayload> {
    let queries_volume = fields.iter().any(|field| field == "volume");
    let queries_muted = fields.iter().any(|field| field == "muted");
    let queries_playback = fields.iter().any(|field| field == "playback");

    let audio_state = if queries_volume || queries_muted {
        query_system_audio_state()?
    } else {
        None
    };
    let playback = if queries_playback {
        query_media_playback_state()?
    } else {
        None
    };

    Ok(SystemControlResultPayload {
        volume: queries_volume.then_some(audio_state.map(|(volume, _)| volume)),
        muted: queries_muted.then_some(audio_state.map(|(_, muted)| muted)),
        playback: queries_playback.then_some(playback),
        pending_power: None,
    })
}

#[cfg(target_os = "windows")]
fn suspend_windows() -> io::Result<()> {
    let (hibernate, force, wakeup_events_disabled) = windows_sleep_request();
    if unsafe {
        windows::Win32::System::Power::SetSuspendState(
            hibernate,
            force,
            wakeup_events_disabled,
        )
    } {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "windows")]
const fn windows_sleep_request() -> (bool, bool, bool) {
    (false, false, false)
}

#[cfg(target_os = "windows")]
fn system_command(action: SystemControlAction) -> Command {
    let command = match action {
        SystemControlAction::Shutdown => {
            let mut command = Command::new("shutdown.exe");
            command.args(["/s", "/t", "0"]);
            command
        }
        SystemControlAction::Lock => {
            let mut command = Command::new("rundll32.exe");
            command.arg("user32.dll,LockWorkStation");
            command
        }
        SystemControlAction::Sleep => unreachable!("sleep is handled through SetSuspendState"),
        _ => unreachable!(
            "media, audio, Wake-on-LAN, and display actions are handled before system commands"
        ),
    };
    command
}

#[cfg(target_os = "macos")]
fn system_command(action: SystemControlAction) -> Command {
    let command = match action {
        SystemControlAction::Sleep => {
            let mut command = Command::new("pmset");
            command.args(["sleepnow"]);
            command
        }
        // `shutdown` needs root; asking loginwindow performs a normal user shutdown.
        SystemControlAction::Shutdown => {
            let mut command = Command::new("/usr/bin/osascript");
            command.args(["-e", "tell application \"loginwindow\" to «event aevtshut»"]);
            command
        }
        SystemControlAction::Lock => unreachable!("lock is handled through SACLockScreenImmediate"),
        _ => unreachable!(
            "media, audio, Wake-on-LAN, and display actions are handled before system commands"
        ),
    };
    command
}

/// The `CGSession -suspend` tool was removed from macOS; the login framework still exports the
/// call the menu bar uses for "Lock Screen".
#[cfg(target_os = "macos")]
fn lock_macos_screen() -> io::Result<()> {
    const LOGIN_FRAMEWORK: &[u8] = b"/System/Library/PrivateFrameworks/login.framework/Versions/Current/login\0";
    const SYMBOL: &[u8] = b"SACLockScreenImmediate\0";
    unsafe {
        let handle = libc::dlopen(LOGIN_FRAMEWORK.as_ptr().cast(), libc::RTLD_NOW);
        if handle.is_null() {
            return Err(io::Error::other("login framework is unavailable"));
        }
        let symbol = libc::dlsym(handle, SYMBOL.as_ptr().cast());
        if symbol.is_null() {
            return Err(io::Error::other("SACLockScreenImmediate is unavailable"));
        }
        let lock: extern "C" fn() -> i32 = std::mem::transmute(symbol);
        match lock() {
            0 => Ok(()),
            code => Err(io::Error::other(format!("SACLockScreenImmediate failed with {code}"))),
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn system_command(action: SystemControlAction) -> Command {
    let mut command = Command::new("loginctl");
    match action {
        SystemControlAction::Sleep => {
            command.arg("suspend");
        }
        SystemControlAction::Shutdown => {
            command.arg("poweroff");
        }
        SystemControlAction::Lock => {
            command.arg("lock-session");
        }
        _ => unreachable!(
            "media, audio, Wake-on-LAN, and display actions are handled before system commands"
        ),
    }
    command
}

#[cfg(not(any(target_os = "windows", target_os = "macos", unix)))]
fn system_command(_action: SystemControlAction) -> Command {
    Command::new("false")
}

#[cfg(windows)]
fn execute_media_control(action: SystemControlAction) -> io::Result<SystemControlExecution> {
    with_manager(move |manager| {
        let Some(session) = optional_object(manager.GetCurrentSession())? else {
            return Ok(SystemControlExecution::Ignored);
        };
        let succeeded = match action {
            SystemControlAction::Play => session.TryPlayAsync(),
            SystemControlAction::Pause => session.TryPauseAsync(),
            SystemControlAction::Next => session.TrySkipNextAsync(),
            SystemControlAction::Previous => session.TrySkipPreviousAsync(),
            _ => unreachable!("only media transport actions reach this function"),
        }?
        .get()?;
        if succeeded {
            Ok(SystemControlExecution::Executed)
        } else {
            Ok(SystemControlExecution::Ignored)
        }
    })
    .map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn execute_media_control(action: SystemControlAction) -> io::Result<SystemControlExecution> {
    use crate::macos_media::{send_command, MediaCommand};
    let command = match action {
        SystemControlAction::Play => MediaCommand::Play,
        SystemControlAction::Pause => MediaCommand::Pause,
        SystemControlAction::Next => MediaCommand::NextTrack,
        SystemControlAction::Previous => MediaCommand::PreviousTrack,
        _ => unreachable!("only media transport actions reach this function"),
    };
    Ok(if send_command(command)? {
        SystemControlExecution::Executed
    } else {
        SystemControlExecution::Ignored
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn execute_media_control(_action: SystemControlAction) -> io::Result<SystemControlExecution> {
    Ok(SystemControlExecution::Ignored)
}

#[cfg(windows)]
fn query_media_playback_state() -> io::Result<Option<String>> {
    use windows::Media::Control::GlobalSystemMediaTransportControlsSessionPlaybackStatus as Status;

    with_manager(|manager| {
        let Some(session) = optional_object(manager.GetCurrentSession())? else {
            return Ok(None);
        };
        let Ok(playback_info) = session.GetPlaybackInfo() else {
            return Ok(None);
        };
        let Ok(status) = playback_info.PlaybackStatus() else {
            return Ok(None);
        };
        let state = match status {
            Status::Playing => Some("playing"),
            Status::Paused => Some("paused"),
            Status::Stopped => Some("stopped"),
            _ => None,
        };
        Ok(state.map(str::to_string))
    })
    .map_err(io::Error::other)
}

#[cfg(target_os = "macos")]
fn query_media_playback_state() -> io::Result<Option<String>> {
    let snapshot = crate::macos_media::now_playing_blocking(std::time::Duration::from_secs(2))?;
    Ok(snapshot.map(|item| if item.playing { "playing" } else { "paused" }.to_string()))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn query_media_playback_state() -> io::Result<Option<String>> {
    Ok(None)
}

#[cfg(windows)]
fn set_system_volume(volume: i32) -> io::Result<SystemControlExecution> {
    let _runtime = WindowsRuntimeGuard::initialize()?;
    let endpoint = default_audio_endpoint_volume()?;
    unsafe {
        endpoint
            .SetMasterVolumeLevelScalar(volume as f32 / 100.0, std::ptr::null())
            .map_err(windows_error)?;
        endpoint.SetMute(false, std::ptr::null()).map_err(windows_error)?;
    }
    Ok(SystemControlExecution::Executed)
}

#[cfg(target_os = "macos")]
fn set_system_volume(volume: i32) -> io::Result<SystemControlExecution> {
    let script = format!("set volume output volume {} without output muted", volume.clamp(0, 100));
    let status = Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    Ok(if status.success() {
        SystemControlExecution::Executed
    } else {
        SystemControlExecution::Ignored
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
fn set_system_volume(_volume: i32) -> io::Result<SystemControlExecution> {
    Ok(SystemControlExecution::Ignored)
}

#[cfg(windows)]
fn query_system_audio_state() -> io::Result<Option<(i32, bool)>> {
    let _runtime = WindowsRuntimeGuard::initialize()?;
    let endpoint = default_audio_endpoint_volume()?;
    let volume = unsafe {
        endpoint
            .GetMasterVolumeLevelScalar()
            .map_err(windows_error)?
    };
    let volume = (volume * 100.0).round().clamp(0.0, 100.0) as i32;
    let natively_muted = unsafe { endpoint.GetMute().map_err(windows_error)? }.as_bool();
    Ok(Some((volume, volume == 0 || natively_muted)))
}

#[cfg(target_os = "macos")]
fn query_system_audio_state() -> io::Result<Option<(i32, bool)>> {
    let output = Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "set settings to get volume settings",
            "-e",
            "return (output volume of settings as text) & \",\" & (output muted of settings as text)",
        ])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other("osascript failed to read volume settings"));
    }
    Ok(parse_macos_volume_settings(&String::from_utf8_lossy(&output.stdout)))
}

/// Parses `"<volume>,<muted>"`; devices without a software volume report `missing value`.
#[cfg(any(target_os = "macos", test))]
fn parse_macos_volume_settings(output: &str) -> Option<(i32, bool)> {
    let (volume, muted) = output.trim().split_once(',')?;
    let volume = volume.trim().parse::<i32>().ok()?.clamp(0, 100);
    let muted = muted.trim() == "true";
    Some((volume, volume == 0 || muted))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn query_system_audio_state() -> io::Result<Option<(i32, bool)>> {
    Ok(None)
}

#[cfg(windows)]
fn default_audio_endpoint_volume(
) -> io::Result<windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume> {
    use windows::Win32::{
        Media::Audio::{
            Endpoints::IAudioEndpointVolume, eMultimedia, eRender, IMMDeviceEnumerator,
            MMDeviceEnumerator,
        },
        System::Com::{CoCreateInstance, CLSCTX_ALL},
    };

    let enumerator: IMMDeviceEnumerator = unsafe {
        CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(windows_error)?
    };
    let device = unsafe {
        enumerator
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .map_err(windows_error)?
    };
    unsafe {
        device
            .Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None)
            .map_err(windows_error)
    }
}

#[cfg(windows)]
struct WindowsRuntimeGuard;

#[cfg(windows)]
impl WindowsRuntimeGuard {
    fn initialize() -> io::Result<Self> {
        unsafe {
            windows::Win32::System::WinRT::RoInitialize(
                windows::Win32::System::WinRT::RO_INIT_MULTITHREADED,
            )
            .map_err(windows_error)?;
        }
        Ok(Self)
    }
}

#[cfg(windows)]
impl Drop for WindowsRuntimeGuard {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::WinRT::RoUninitialize();
        }
    }
}

#[cfg(windows)]
fn windows_error(error: windows::core::Error) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests {
    use crate::protocol::{SystemControlAction, SystemControlResultPayload};

    #[test]
    fn parses_macos_volume_settings() {
        assert_eq!(super::parse_macos_volume_settings("35,false\n"), Some((35, false)));
        assert_eq!(super::parse_macos_volume_settings("35,true"), Some((35, true)));
        assert_eq!(super::parse_macos_volume_settings("0,false"), Some((0, true)));
        assert_eq!(super::parse_macos_volume_settings("missing value,false"), None);
    }

    #[test]
    fn recognizes_documented_actions() {
        assert_eq!(SystemControlAction::parse("sleep"), Some(SystemControlAction::Sleep));
        assert_eq!(SystemControlAction::parse("shutdown"), Some(SystemControlAction::Shutdown));
        assert_eq!(SystemControlAction::parse("lock"), Some(SystemControlAction::Lock));
        assert_eq!(
            SystemControlAction::parse("cancel-power"),
            Some(SystemControlAction::CancelPower)
        );
        assert_eq!(SystemControlAction::parse("play"), Some(SystemControlAction::Play));
        assert_eq!(SystemControlAction::parse("pause"), Some(SystemControlAction::Pause));
        assert_eq!(SystemControlAction::parse("next"), Some(SystemControlAction::Next));
        assert_eq!(
            SystemControlAction::parse("previous"),
            Some(SystemControlAction::Previous)
        );
        assert_eq!(
            SystemControlAction::parse("set-volume"),
            Some(SystemControlAction::SetVolume)
        );
        assert_eq!(SystemControlAction::parse("mute"), Some(SystemControlAction::Mute));
        assert_eq!(
            SystemControlAction::parse("wake-on-lan"),
            Some(SystemControlAction::WakeOnLan)
        );
        assert_eq!(
            SystemControlAction::parse("display-off"),
            Some(SystemControlAction::DisplayOff)
        );
        assert_eq!(
            SystemControlAction::parse("display-on"),
            Some(SystemControlAction::DisplayOn)
        );
        assert_eq!(SystemControlAction::parse("restart"), None);
    }

    #[test]
    fn identifies_actions_that_support_delays() {
        assert!(SystemControlAction::Sleep.supports_delay());
        assert!(SystemControlAction::Shutdown.supports_delay());
        assert!(SystemControlAction::Lock.supports_delay());
        assert!(SystemControlAction::DisplayOff.supports_delay());
        assert!(SystemControlAction::DisplayOn.supports_delay());
        assert!(!SystemControlAction::CancelPower.supports_delay());
    }

    #[test]
    fn validates_volume_only_for_set_volume() {
        assert!(SystemControlAction::SetVolume.accepts_volume(Some(0)));
        assert!(SystemControlAction::SetVolume.accepts_volume(Some(100)));
        assert!(!SystemControlAction::SetVolume.accepts_volume(None));
        assert!(!SystemControlAction::SetVolume.accepts_volume(Some(101)));
        assert!(SystemControlAction::Mute.accepts_volume(None));
        assert!(!SystemControlAction::Mute.accepts_volume(Some(20)));
    }

    #[test]
    fn validates_wake_on_lan_mac_and_magic_packet() {
        let mac = "01:23:45:67:89:ab";
        assert!(SystemControlAction::WakeOnLan.accepts_target_mac(Some(mac)));
        assert!(!SystemControlAction::WakeOnLan.accepts_target_mac(Some("01:23:45:67:89")));
        assert!(!SystemControlAction::Sleep.accepts_target_mac(Some(mac)));

        let packet = super::wake_on_lan_magic_packet(mac).expect("valid magic packet");
        assert_eq!(&packet[..6], &[0xff; 6]);
        assert_eq!(&packet[6..12], &[1, 35, 69, 103, 137, 171]);
        assert_eq!(&packet[96..], &[1, 35, 69, 103, 137, 171]);
    }

    #[test]
    fn ignores_parameters_on_display_actions() {
        for action in [
            SystemControlAction::DisplayOff,
            SystemControlAction::DisplayOn,
        ] {
            assert!(action.accepts_volume(Some(101)));
            assert!(action.accepts_target_mac(Some("ignored")));
        }
    }

    #[test]
    fn serializes_unavailable_requested_state_as_null() {
        let payload = SystemControlResultPayload {
            volume: Some(None),
            muted: Some(Some(true)),
            playback: None,
            pending_power: None,
        };

        assert_eq!(
            serde_json::to_string(&payload).expect("serialize system state"),
            r#"{"volume":null,"muted":true}"#,
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_sleep_request_never_requests_hibernation() {
        assert_eq!(super::windows_sleep_request(), (false, false, false));
    }
}
