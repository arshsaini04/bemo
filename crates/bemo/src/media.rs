//! Media sessions through GSMTC (`Windows.Media.Control`). WinRT events arrive on
//! pool threads and only post `WM_APP_MEDIA`; all state lives on the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Foundation::TypedEventHandler;
use windows::Media::Control::*;
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PWSTR, Result, RuntimeType};

use crate::overlay::View;

pub const WM_APP_MEDIA: u32 = WM_APP + 3;
/// `WM_APP_MEDIA` wparam: the session list changed, so re-subscribe.
pub const SESSIONS: usize = 0;
/// Track metadata changed (new art).
pub const TRACK: usize = 1;
/// Playback state or position changed.
pub const TICK: usize = 2;
/// A title and thumbnail fetched off the UI thread; lparam is a `Box<Fetched>`.
pub const ART: usize = 3;

/// What `read_track`'s pool-thread fetch found. `None` fields mean the read failed.
struct Fetched {
    req: u32,
    title: Option<String>,
    art: Option<Vec<u8>>,
}

/// Set while the disk is open. Playback/timeline events are dropped otherwise,
/// so a hidden Bemo isn't woken every time a browser reports its position.
pub static LIVE: AtomicBool = AtomicBool::new(false);

type Session = GlobalSystemMediaTransportControlsSession;
type Manager = GlobalSystemMediaTransportControlsSessionManager;
type MediaProperties = GlobalSystemMediaTransportControlsSessionMediaProperties;

/// 100 ns ticks, as GSMTC reports them.
const SECOND: i64 = 10_000_000;
/// Longest the spinner shows after Next/Prev if the player never reports the new track.
const SKIP_TIMEOUT: i64 = 3 * SECOND;

pub struct Media {
    mgr: Manager,
    hwnd: isize,
    /// Each session we listen to, with its three event tokens.
    subs: Vec<(Session, [i64; 3])>,
    /// The session the user cycled to; `None` follows Windows' current one.
    pick: Option<HSTRING>,
    /// The session shown, re-picked only on session/track events (see `refresh_session`).
    current: Option<Session>,
    /// Id of the newest art fetch; older ones that finish late are dropped.
    art_req: u32,
    count: usize,
    index: usize,
    playing: bool,
    can_play: bool,
    can_next: bool,
    can_prev: bool,
    can_seek: bool,
    /// start, end, position, time of position (FILETIME ticks), rate.
    timeline: Option<(i64, i64, i64, i64, f64)>,
    /// Encoded thumbnail of the newest track that had one; kept for the idle state.
    pub art: Vec<u8>,
    /// Bumped whenever `art` changes, so the renderer knows to decode it again.
    pub art_gen: u32,
    has_art: bool,
    /// Caption for the pill under the disk.
    title: String,
    /// The player reports it is switching tracks.
    changing: bool,
    /// When Next/Prev was clicked (FILETIME ticks); cleared when the new track arrives.
    skipped_at: Option<i64>,
}

fn now() -> i64 {
    let ft = unsafe { GetSystemTimeAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

fn poster<S: RuntimeType + 'static, A: RuntimeType + 'static>(hwnd: isize, kind: usize) -> TypedEventHandler<S, A> {
    TypedEventHandler::new(move |_, _| {
        if kind != TICK || LIVE.load(Ordering::Relaxed) {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd as _)), WM_APP_MEDIA, WPARAM(kind), LPARAM(0));
            }
        }
        Ok(())
    })
}

/// "Title · Artist", or whichever of the two the player reports.
fn caption(props: &MediaProperties) -> String {
    let title = props.Title().map(|t| t.to_string_lossy()).unwrap_or_default();
    let artist = props.Artist().map(|t| t.to_string_lossy()).unwrap_or_default();
    match (title.trim(), artist.trim()) {
        (t, "") => t.to_string(),
        ("", a) => a.to_string(),
        (t, a) => format!("{t} · {a}"),
    }
}

/// Reads a thumbnail into memory; it is small (tens of KB).
fn read_art(props: &MediaProperties) -> Result<Vec<u8>> {
    let stream = props.Thumbnail()?.OpenReadAsync()?.join()?;
    let len = stream.Size()? as u32;
    let reader = DataReader::CreateDataReader(&stream)?;
    reader.LoadAsync(len)?.join()?;
    let mut buf = vec![0u8; len as usize];
    reader.ReadBytes(&mut buf)?;
    Ok(buf)
}

impl Media {
    pub fn new(hwnd: HWND) -> Result<Self> {
        let mgr = Manager::RequestAsync()?.join()?;
        let hwnd = hwnd.0 as isize;
        mgr.SessionsChanged(&poster(hwnd, SESSIONS))?;
        mgr.CurrentSessionChanged(&poster(hwnd, TRACK))?;
        let mut m = Self {
            mgr,
            hwnd,
            subs: Vec::new(),
            pick: None,
            current: None,
            art_req: 0,
            count: 0,
            index: 0,
            playing: false,
            can_play: false,
            can_next: false,
            can_prev: false,
            can_seek: false,
            timeline: None,
            art: Vec::new(),
            art_gen: 0,
            has_art: false,
            title: String::new(),
            changing: false,
            skipped_at: None,
        };
        m.on_event(SESSIONS, LPARAM(0));
        Ok(m)
    }

    /// Handles a `WM_APP_MEDIA` with the given wparam and lparam.
    pub fn on_event(&mut self, kind: usize, lparam: LPARAM) {
        if kind == ART {
            // SAFETY: only `read_track`'s fetch posts ART, with a leaked `Box<Fetched>`.
            let f = unsafe { Box::from_raw(lparam.0 as *mut Fetched) };
            if f.req == self.art_req {
                self.apply(*f);
            }
            return;
        }
        if kind == SESSIONS {
            self.subscribe();
        }
        if kind != TICK {
            self.refresh_session();
        }
        let r = if kind == TICK { self.read_state().map(|_| ()) } else { self.read_track() };
        if let Err(e) = r {
            crate::log(&format!("media refresh failed: {e:?}"));
        }
    }

    fn subscribe(&mut self) {
        for (s, [a, b, c]) in self.subs.drain(..) {
            let _ = s.RemoveMediaPropertiesChanged(a);
            let _ = s.RemovePlaybackInfoChanged(b);
            let _ = s.RemoveTimelinePropertiesChanged(c);
        }
        let Ok(list) = self.mgr.GetSessions() else { return };
        let h = self.hwnd;
        for s in list {
            let tokens = (|| -> Result<[i64; 3]> {
                Ok([
                    s.MediaPropertiesChanged(&poster(h, TRACK))?,
                    s.PlaybackInfoChanged(&poster(h, TICK))?,
                    s.TimelinePropertiesChanged(&poster(h, TICK))?,
                ])
            })();
            if let Ok(t) = tokens {
                self.subs.push((s, t));
            }
        }
    }

    /// Picks the session shown (the one cycled to, else Windows' current one, else the first) and
    /// caches it in `current`. Each pick is a few cross-process calls, so it runs only on events.
    fn refresh_session(&mut self) -> Option<Session> {
        let picked = (|| {
            let list: Vec<Session> = self.mgr.GetSessions().ok()?.into_iter().collect();
            self.count = list.len();
            let current = self.mgr.GetCurrentSession().ok().and_then(|c| c.SourceAppUserModelId().ok());
            let want = self.pick.clone().or(current);
            let i = list.iter().position(|s| s.SourceAppUserModelId().ok() == want).unwrap_or(0);
            self.index = i;
            list.into_iter().nth(i)
        })();
        self.current = picked;
        if self.current.is_none() {
            self.count = 0;
        }
        self.current.clone()
    }

    /// Runs `f` on the shown session; if that fails (the player closed since), re-picks once and retries.
    /// `None` when there is no session at all.
    fn on_session<T>(&mut self, f: impl Fn(&Session) -> Result<T>) -> Option<Result<T>> {
        let r = f(self.current.as_ref()?);
        if r.is_ok() {
            return Some(r);
        }
        Some(f(&self.refresh_session()?))
    }

    /// Playback state and position only: synchronous and cheap.
    fn read_state(&mut self) -> Result<Option<Session>> {
        self.read_state_once().or_else(|_| {
            self.refresh_session();
            self.read_state_once()
        })
    }

    fn read_state_once(&mut self) -> Result<Option<Session>> {
        let Some(s) = self.current.clone() else {
            self.playing = false;
            self.can_next = false;
            self.can_prev = false;
            self.can_seek = false;
            self.can_play = true; // Play resumes the last player with the media key.
            self.timeline = None;
            return Ok(None);
        };
        let info = s.GetPlaybackInfo()?;
        let c = info.Controls()?;
        let status = info.PlaybackStatus()?;
        self.playing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing;
        self.changing = status == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Changing;
        self.can_play = c.IsPlayPauseToggleEnabled()? || c.IsPlayEnabled()? || c.IsPauseEnabled()?;
        self.can_next = c.IsNextEnabled()?;
        self.can_prev = c.IsPreviousEnabled()?;
        self.can_seek = c.IsPlaybackPositionEnabled()?;
        let rate = info.PlaybackRate().and_then(|r| r.Value()).unwrap_or(1.0);
        let t = s.GetTimelineProperties()?;
        let (start, end) = (t.StartTime()?.duration, t.EndTime()?.duration);
        self.timeline = (end > start).then(|| -> Result<_> {
            Ok((start, end, t.Position()?.duration, t.LastUpdatedTime()?.universal_time, rate))
        }).transpose()?;
        Ok(Some(s))
    }

    /// State now, then the title and thumbnail. Those take a few async round trips (100+ ms in some
    /// players), so they're read on a pool thread and come back as an `ART` message.
    fn read_track(&mut self) -> Result<()> {
        self.skipped_at = None; // the new track arrived
        let Some(s) = self.read_state()? else {
            return Ok(());
        };
        self.art_req = self.art_req.wrapping_add(1);
        let (req, hwnd) = (self.art_req, self.hwnd);
        s.TryGetMediaPropertiesAsync()?.when(move |props| {
            let props = props.ok();
            let f = Box::new(Fetched {
                req,
                title: props.as_ref().map(caption),
                art: props.as_ref().and_then(|p| read_art(p).ok()),
            });
            let p = Box::into_raw(f);
            unsafe {
                if PostMessageW(Some(HWND(hwnd as _)), WM_APP_MEDIA, WPARAM(ART), LPARAM(p as isize)).is_err() {
                    drop(Box::from_raw(p)); // window gone: nobody will free it
                }
            }
        })
    }

    fn apply(&mut self, f: Fetched) {
        // Kept when the read fails, and when nothing is playing, so the idle disk names the last track.
        if let Some(t) = f.title {
            self.title = t;
        }
        match f.art {
            Some(bytes) if !bytes.is_empty() => {
                self.has_art = true;
                if bytes != self.art {
                    self.art = bytes;
                    self.art_gen += 1;
                }
            }
            // No thumbnail (yet): Spotify and browsers often send it in a second event.
            _ => self.has_art = false,
        }
    }

    /// Current position in ticks, extrapolated from the last report while playing.
    fn position(&self) -> Option<(i64, i64, i64)> {
        let (start, end, pos, at, rate) = self.timeline?;
        let pos = if self.playing { pos + ((now() - at) as f64 * rate) as i64 } else { pos };
        Some((start, end, pos.clamp(start, end)))
    }

    /// What the disk draws. `drag` is a ring position (0..1) being dragged.
    pub fn view(&self, drag: Option<f32>) -> View {
        let idle = self.count == 0;
        View {
            playing: self.playing,
            can_play: self.can_play,
            can_next: self.can_next,
            can_prev: self.can_prev,
            progress: drag.or_else(|| {
                self.position().map(|(s, e, p)| (p - s) as f32 / (e - s) as f32)
            }),
            sessions: self.count,
            index: self.index,
            art: idle || self.has_art,
            dim: idle,
            loading: self.changing || self.skipped_at.is_some_and(|t| now() - t < SKIP_TIMEOUT),
            title: self.title.clone(),
            ..Default::default()
        }
    }

    pub fn toggle(&mut self) {
        match self.on_session(|s| s.TryTogglePlayPauseAsync()) {
            Some(r) => fire(r),
            None => media_key(VK_MEDIA_PLAY_PAUSE),
        }
    }

    pub fn skip(&mut self, next: bool) {
        if let Some(r) = self.on_session(|s| if next { s.TrySkipNextAsync() } else { s.TrySkipPreviousAsync() }) {
            fire(r);
            self.skipped_at = Some(now());
        }
    }

    /// Cycles to the next session and reloads its art.
    pub fn cycle(&mut self) {
        let Ok(list) = self.mgr.GetSessions() else { return };
        let n = list.Size().unwrap_or(0) as usize;
        if n > 1 {
            let next = list.GetAt(((self.index + 1) % n) as u32).ok();
            self.pick = next.and_then(|s| s.SourceAppUserModelId().ok());
            self.on_event(TRACK, LPARAM(0));
        }
    }

    /// The shown player's app id (see `open_app`).
    pub fn app_id(&mut self) -> Option<String> {
        self.on_session(|s| s.SourceAppUserModelId())?.ok().map(|s| s.to_string_lossy())
    }

    /// Forgets the cycled-to session, so the next show follows Windows' current one.
    pub fn reset_pick(&mut self) {
        self.pick = None;
    }

    /// Seeks by `secs`, relative to the current position.
    pub fn seek_by(&mut self, secs: i64) {
        if let Some((s, e, p)) = self.position() {
            self.seek_to(p + secs * SECOND, s, e);
        }
    }

    /// Seeks to `frac` (0..1) of the track.
    pub fn seek_frac(&mut self, frac: f32) {
        if let Some((s, e, _)) = self.position() {
            self.seek_to(s + ((e - s) as f64 * frac as f64) as i64, s, e);
        }
    }

    fn seek_to(&mut self, pos: i64, start: i64, end: i64) {
        if !self.can_seek {
            return;
        }
        let pos = pos.clamp(start, end);
        if let Some(r) = self.on_session(|s| s.TryChangePlaybackPositionAsync(pos)) {
            fire(r);
            // Move the ring now; the app's own timeline event confirms it later.
            if let Some(t) = &mut self.timeline {
                t.2 = pos;
                t.3 = now();
            }
        }
    }
}

/// Starts a GSMTC request without waiting for the app to answer.
fn fire<T>(op: Result<T>) {
    if let Err(e) = op {
        crate::log(&format!("media command failed: {e:?}"));
    }
}

fn media_key(vk: VIRTUAL_KEY) {
    let key = |flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, dwFlags: flags, ..Default::default() } },
    };
    unsafe {
        SendInput(&[key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)], size_of::<INPUT>() as i32);
    }
}

/// The part of a player's app id that names its process: "Spotify.exe" → "spotify",
/// "MSEdge" → "msedge". `None` for Store apps ("Package_hash!App"), which the shell activates.
fn process_stem(id: &str) -> Option<String> {
    let id = id.to_ascii_lowercase();
    (!id.contains('!')).then(|| id.strip_suffix(".exe").unwrap_or(&id).to_string())
}

/// First visible, unowned, titled top-level window whose process exe stem is `stem`.
fn find_window(stem: &str) -> Option<HWND> {
    unsafe extern "system" fn each(w: HWND, lp: LPARAM) -> windows::core::BOOL {
        let (stem, found) = unsafe { &mut *(lp.0 as *mut (&str, Option<HWND>)) };
        unsafe {
            if !IsWindowVisible(w).as_bool() || GetWindow(w, GW_OWNER).is_ok() || GetWindowTextLengthW(w) == 0 {
                return true.into();
            }
            let mut pid = 0;
            GetWindowThreadProcessId(w, Some(&mut pid));
            let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true.into() };
            let mut buf = [0u16; 260];
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
            let _ = CloseHandle(p);
            let path = String::from_utf16_lossy(&buf[..n as usize]).to_ascii_lowercase();
            let file = path.rsplit('\\').next().unwrap_or("");
            if ok && file.strip_suffix(".exe") == Some(*stem) {
                *found = Some(w);
                return false.into(); // stop
            }
        }
        true.into()
    }
    let mut state: (&str, Option<HWND>) = (stem, None);
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut state as *mut _ as isize));
    }
    state.1
}

/// Brings the player to the front: its open window if there is one, else the shell
/// launches it by app id, which also brings a running Store app forward.
pub fn open_app(id: &str) {
    if let Some(w) = process_stem(id).and_then(|s| find_window(&s)) {
        unsafe {
            if IsIconic(w).as_bool() {
                let _ = ShowWindow(w, SW_RESTORE);
            }
            let _ = SetForegroundWindow(w);
        }
        return;
    }
    // "x.exe" ids go through App Paths; everything else is an AUMID in the Apps folder.
    let target = if id.to_ascii_lowercase().ends_with(".exe") { id.to_string() } else { format!("shell:AppsFolder\\{id}") };
    crate::shell_open(HSTRING::from(target));
}

#[cfg(test)]
mod tests {
    use super::process_stem;

    #[test]
    fn app_ids_map_to_process_names() {
        assert_eq!(process_stem("Spotify.exe").as_deref(), Some("spotify"));
        assert_eq!(process_stem("MSEdge").as_deref(), Some("msedge"));
        assert_eq!(process_stem("Chrome").as_deref(), Some("chrome"));
        assert_eq!(process_stem("Microsoft.ZuneMusic_8wekyb3d8bbwe!Microsoft.ZuneMusic"), None);
    }
}

#[cfg(test)]
mod live_tests {
    /// Real sessions: `cargo test -- --ignored --nocapture`. Lists each player's id and its window; focuses nothing.
    #[test]
    #[ignore]
    fn sessions_map_to_windows() {
        let mgr = super::Manager::RequestAsync().unwrap().join().unwrap();
        for s in mgr.GetSessions().unwrap() {
            let id = s.SourceAppUserModelId().unwrap().to_string_lossy();
            let w = super::process_stem(&id).and_then(|st| super::find_window(&st));
            println!("{id} -> window {w:?}");
        }
    }
}
