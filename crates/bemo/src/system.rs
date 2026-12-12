//! Wi-Fi and Bluetooth through `Windows.Devices.Radios`, and display brightness through
//! DDC/CI (external monitors) or WMI (laptop panel). Opened on show and dropped on hide,
//! like `volume.rs`. A radio switch completes on a pool thread and only posts `WM_APP_SYSTEM`.

use std::cell::Cell;

use windows::Devices::Radios::*;
use windows::Win32::Devices::Display::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::*;
use windows::Win32::System::Wmi::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL, WM_APP};
use windows::core::{BSTR, Error, PCWSTR, Result, w};

use crate::overlay::View;

/// wparam: 1 when the radio switch was allowed; lparam: 0 Wi-Fi, 1 Bluetooth.
pub const WM_APP_SYSTEM: u32 = WM_APP + 5;

pub struct System {
    wifi: Option<Radio>,
    bt: Option<Radio>,
    bright: Option<Brightness>,
}

impl System {
    pub fn open(mon: HMONITOR) -> Self {
        let radios = Radio::GetRadiosAsync().and_then(|op| op.join());
        let find = |kind| radios.as_ref().ok()?.into_iter().find(|r| r.Kind() == Ok(kind));
        let bright = Brightness::ddc(mon).or_else(|_| Brightness::wmi());
        if let Err(e) = &bright {
            crate::log(&format!("brightness unavailable: {e:?}"));
        }
        Self { wifi: find(RadioKind::WiFi), bt: find(RadioKind::Bluetooth), bright: bright.ok() }
    }

    /// Flips Wi-Fi (`bt == false`) or Bluetooth. A missing radio is greyed out and ignores clicks.
    pub fn toggle(&self, hwnd: HWND, bt: bool) {
        let Some(r) = (if bt { &self.bt } else { &self.wifi }) else { return };
        let to = if r.State() == Ok(RadioState::On) { RadioState::Off } else { RadioState::On };
        // Docs require this before SetStateAsync; without it, switching on can be refused.
        if let Ok(a) = Radio::RequestAccessAsync().and_then(|op| op.join()) {
            if a != RadioAccessStatus::Allowed {
                crate::log(&format!("radio access: {a:?}"));
            }
        }
        let hwnd = hwnd.0 as isize;
        let started = r.SetStateAsync(to).and_then(|op| {
            op.when(move |s| unsafe {
                let ok = s == Ok(RadioAccessStatus::Allowed);
                if !ok {
                    crate::log(&format!("{} -> {to:?} refused: {s:?}", if bt { "bluetooth" } else { "wifi" }));
                }
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_APP_SYSTEM, WPARAM(ok as usize), LPARAM(bt as isize));
            })
        });
        if started.is_err() {
            settings(bt);
        }
    }

    /// `notches` steps of `step` (0..1), landing on that step's grid.
    pub fn step_brightness(&mut self, notches: i64, step: f32) {
        if let Some(b) = &mut self.bright {
            let to = ((b.level() / step).round() + notches as f32) * step;
            if let Err(e) = b.set(to.clamp(0.0, 1.0)) {
                crate::log(&format!("set brightness failed: {e:?}"));
            }
        }
    }

    pub fn fill(&self, view: &mut View) {
        let on = |r: &Option<Radio>| r.as_ref().and_then(|r| r.State().ok()).map(|s| s == RadioState::On);
        view.wifi = on(&self.wifi);
        view.bluetooth = on(&self.bt);
        view.brightness = self.bright.as_ref().map(Brightness::level);
    }
}

/// Handles a `WM_APP_SYSTEM`: a denied switch falls back to Windows' own page.
pub fn on_done(wparam: WPARAM, lparam: LPARAM) {
    if wparam.0 == 0 {
        settings(lparam.0 != 0);
    }
}

fn settings(bt: bool) {
    let page = if bt { w!("ms-settings:bluetooth") } else { w!("ms-settings:network-wifi") };
    unsafe {
        ShellExecuteW(None, w!("open"), page, None, None, SW_SHOWNORMAL);
    }
}

/// The level is cached: DDC reads take tens of ms and WMI reads are a query.
/// shortcut: Fn-key changes made while the disk is open don't show until the next show; fine for a few-second overlay.
enum Brightness {
    Ddc { mons: Vec<PHYSICAL_MONITOR>, handle: HANDLE, min: u32, max: u32, cur: Cell<u32> },
    Wmi { svc: IWbemServices, path: BSTR, args: IWbemClassObject, cur: Cell<u8> },
}

impl Brightness {
    fn ddc(mon: HMONITOR) -> Result<Self> {
        unsafe {
            let mut n = 0;
            GetNumberOfPhysicalMonitorsFromHMONITOR(mon, &mut n)?;
            let mut mons = vec![PHYSICAL_MONITOR::default(); n as usize];
            GetPhysicalMonitorsFromHMONITOR(mon, &mut mons)?;
            for m in &mons {
                let (mut min, mut cur, mut max) = (0, 0, 0);
                if GetMonitorBrightness(m.hPhysicalMonitor, &mut min, &mut cur, &mut max) != 0 && max > min {
                    let handle = m.hPhysicalMonitor;
                    return Ok(Self::Ddc { mons, handle, min, max, cur: Cell::new(cur) });
                }
            }
            let _ = DestroyPhysicalMonitors(&mons);
            Err(Error::from_thread())
        }
    }

    /// shortcut: always drives the first WMI panel, even when the disk is on an external monitor without DDC/CI; map InstanceName to the HMONITOR if that matters.
    fn wmi() -> Result<Self> {
        unsafe {
            let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
            let none = BSTR::new();
            let svc = loc.ConnectServer(&BSTR::from("ROOT\\WMI"), &none, &none, &none, 0, &none, None)?;
            // Without impersonation WMI answers WBEM_E_ACCESS_DENIED. 10/0 = RPC_C_AUTHN_WINNT/RPC_C_AUTHZ_NONE (Rpc feature not enabled).
            CoSetProxyBlanket(&svc, 10, 0, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
            let cur = VariantToUInt32(&prop(&first(&svc, "SELECT CurrentBrightness FROM WmiMonitorBrightness")?, w!("CurrentBrightness"))?)?;
            let mut buf = [0u16; 512];
            let mut pv = prop(&first(&svc, "SELECT __PATH FROM WmiMonitorBrightnessMethods")?, w!("__PATH"))?;
            VariantToString(&pv, &mut buf)?;
            VariantClear(&mut pv)?; // VARIANT has no Drop here; this frees the BSTR
            let path = BSTR::from_wide(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);

            let mut class = None;
            svc.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), WBEM_GENERIC_FLAG_TYPE(0), None, Some(&mut class), None)?;
            let mut sig = None;
            class.ok_or(Error::from(E_FAIL))?.GetMethod(w!("WmiSetBrightness"), 0, &mut sig, std::ptr::null_mut())?;
            let args = sig.ok_or(Error::from(E_FAIL))?.SpawnInstance(0)?;
            let mut timeout = VARIANT::default();
            (*timeout.Anonymous.Anonymous).vt = VT_I4; // lVal = 0: apply now
            args.Put(w!("Timeout"), 0, &timeout, 0)?;
            Ok(Self::Wmi { svc, path, args, cur: Cell::new(cur as u8) })
        }
    }

    fn level(&self) -> f32 {
        match self {
            Self::Ddc { min, max, cur, .. } => (cur.get() - min) as f32 / (max - min) as f32,
            Self::Wmi { cur, .. } => cur.get() as f32 / 100.0,
        }
    }

    fn set(&self, level: f32) -> Result<()> {
        unsafe {
            match self {
                Self::Ddc { handle, min, max, cur, .. } => {
                    let v = min + (level * (max - min) as f32).round() as u32;
                    if SetMonitorBrightness(*handle, v) == 0 {
                        return Err(Error::from_thread());
                    }
                    cur.set(v);
                }
                Self::Wmi { svc, path, args, cur } => {
                    let v = (level * 100.0).round() as u8;
                    let mut b = VARIANT::default();
                    (*b.Anonymous.Anonymous).vt = VT_UI1;
                    (*b.Anonymous.Anonymous).Anonymous.bVal = v;
                    args.Put(w!("Brightness"), 0, &b, 0)?;
                    svc.ExecMethod(path, &BSTR::from("WmiSetBrightness"), WBEM_GENERIC_FLAG_TYPE(0), None, args, None, None)?;
                    cur.set(v);
                }
            }
        }
        Ok(())
    }
}

impl Drop for Brightness {
    fn drop(&mut self) {
        if let Self::Ddc { mons, .. } = self {
            unsafe {
                let _ = DestroyPhysicalMonitors(mons);
            }
        }
    }
}

fn first(svc: &IWbemServices, query: &str) -> Result<IWbemClassObject> {
    unsafe {
        let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
        let rows = svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), flags, None)?;
        let (mut row, mut n) = ([None], 0);
        rows.Next(WBEM_INFINITE, &mut row, &mut n).ok()?;
        row[0].take().ok_or(Error::from(E_FAIL))
    }
}

fn prop(obj: &IWbemClassObject, name: PCWSTR) -> Result<VARIANT> {
    let mut v = VARIANT::default();
    unsafe { obj.Get(name, 0, &mut v, None, None)? };
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint};
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};

    /// Real hardware: `cargo test -- --ignored --nocapture`. Nudges brightness up one step, then restores it.
    #[test]
    #[ignore]
    fn reads_and_steps_real_system() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let t = std::time::Instant::now();
        let mut s = System::open(unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) });
        let mut v = View::default();
        s.fill(&mut v);
        println!("open {:?}: wifi {:?} bt {:?} brightness {:?}", t.elapsed(), v.wifi, v.bluetooth, v.brightness);
        let b = v.brightness.expect("no brightness control");
        let t = std::time::Instant::now();
        s.step_brightness(1, 0.05);
        println!("step {:?}", t.elapsed());
        s.fill(&mut v);
        assert!(v.brightness.unwrap() > b);
        s.bright.as_ref().unwrap().set(b).unwrap();
    }
}
