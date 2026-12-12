//! Master volume and mute through Core Audio (`IAudioEndpointVolume`). The default
//! speaker and mic are opened on show and dropped on hide, so a hidden Bemo holds
//! no audio objects and gets no notifications. Changes only post `WM_APP_VOLUME`.

use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};
use windows::core::{Result, implement};

use crate::overlay::View;

pub const WM_APP_VOLUME: u32 = WM_APP + 4;

/// Runs on an audio thread; only wakes the UI thread.
#[implement(IAudioEndpointVolumeCallback)]
struct Notify(isize);

impl IAudioEndpointVolumeCallback_Impl for Notify_Impl {
    fn OnNotify(&self, _: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        unsafe {
            let _ = PostMessageW(Some(HWND(self.0 as _)), WM_APP_VOLUME, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }
}

struct Endpoint {
    vol: IAudioEndpointVolume,
    cb: IAudioEndpointVolumeCallback,
}

impl Endpoint {
    fn open(e: &IMMDeviceEnumerator, flow: EDataFlow, hwnd: HWND) -> Result<Self> {
        unsafe {
            let vol: IAudioEndpointVolume = e.GetDefaultAudioEndpoint(flow, eMultimedia)?.Activate(CLSCTX_ALL, None)?;
            let cb: IAudioEndpointVolumeCallback = Notify(hwnd.0 as isize).into();
            vol.RegisterControlChangeNotify(&cb)?;
            Ok(Self { vol, cb })
        }
    }

    fn muted(&self) -> Option<bool> {
        unsafe { self.vol.GetMute().ok().map(|b| b.as_bool()) }
    }

    fn toggle_mute(&self) {
        if let Some(m) = self.muted() {
            unsafe {
                let _ = self.vol.SetMute(!m, std::ptr::null());
            }
        }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        unsafe {
            let _ = self.vol.UnregisterControlChangeNotify(&self.cb);
        }
    }
}

/// Moves `notches` steps of `step` along the step grid, so 37% + one 2% notch reads 38%, not 39%.
pub(crate) fn stepped(level: f32, notches: i64, step: f32) -> f32 {
    let (n, k) = (level / step, notches as f32);
    // Snap toward the direction of travel first; the epsilon absorbs float noise at grid points.
    let base = if k > 0.0 { (n + 1e-3).floor() } else { (n - 1e-3).ceil() };
    ((base + k) * step).clamp(0.0, 1.0)
}

/// Either endpoint is `None` when the machine has no such device.
pub struct Volume {
    speaker: Option<Endpoint>,
    mic: Option<Endpoint>,
}

impl Volume {
    pub fn open(hwnd: HWND) -> Self {
        let e: Option<IMMDeviceEnumerator> = unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
            .map_err(|e| crate::log(&format!("audio devices unavailable: {e:?}")))
            .ok();
        let open = |flow| e.as_ref().and_then(|e| Endpoint::open(e, flow, hwnd).ok());
        Self { speaker: open(eRender), mic: open(eCapture) }
    }

    /// Changes the master volume by `notches` steps of `step` (0..1 scale). Raising it also unmutes, like Windows' own keys.
    pub fn step(&self, notches: i64, step: f32) {
        let Some(s) = &self.speaker else { return };
        unsafe {
            if let Ok(level) = s.vol.GetMasterVolumeLevelScalar() {
                let _ = s.vol.SetMasterVolumeLevelScalar(stepped(level, notches, step), std::ptr::null());
            }
            if notches > 0 && s.muted() == Some(true) {
                let _ = s.vol.SetMute(false, std::ptr::null());
            }
        }
    }

    pub fn toggle_mute(&self, mic: bool) {
        if let Some(ep) = if mic { &self.mic } else { &self.speaker } {
            ep.toggle_mute();
        }
    }

    pub fn fill(&self, view: &mut View) {
        if let Some(s) = &self.speaker {
            view.volume = unsafe { s.vol.GetMasterVolumeLevelScalar() }.ok();
            view.muted = s.muted();
        }
        view.mic_muted = self.mic.as_ref().and_then(Endpoint::muted);
    }
}

#[cfg(test)]
mod tests {
    use super::stepped;

    #[test]
    fn steps_snap_to_grid_and_clamp() {
        assert!((stepped(0.37, 1, 0.02) - 0.38).abs() < 1e-4);
        assert!((stepped(0.38, 1, 0.02) - 0.40).abs() < 1e-4);
        assert!((stepped(0.37, -1, 0.02) - 0.36).abs() < 1e-4);
        assert!((stepped(0.50, -1, 0.02) - 0.48).abs() < 1e-4);
        assert_eq!(stepped(0.99, 2, 0.02), 1.0);
        assert_eq!(stepped(0.01, -2, 0.02), 0.0);
    }
}
