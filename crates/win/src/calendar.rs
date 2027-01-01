//! The Windows calendar store (Outlook, Microsoft and other accounts added to Windows), read-only:
//! what `calendar.ps1` did through PowerShell, in-process through WinRT's `AppointmentStore`.
//!
//! Runs on the caller's (short-lived) thread; nothing stays registered afterwards. Each WinRT
//! call is awaited with a time limit (the script's `Wait(15000)`): a store that never answers
//! must not keep the sync busy forever.

use std::sync::mpsc;
use std::time::Duration;

use windows::ApplicationModel::Appointments::{
    AppointmentManager, AppointmentProperties, AppointmentStoreAccessType, FindAppointmentsOptions,
};
use windows::Foundation::{DateTime, IAsyncOperation, TimeSpan};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::RuntimeType;

/// calendar.ps1 `Await(..., 15000)`.
const WAIT: Duration = Duration::from_secs(15);
/// 100 ns ticks between 1601-01-01 (WinRT DateTime) and 1970-01-01.
const EPOCH_TICKS: i64 = 116_444_736_000_000_000;

/// One appointment as calendar.ps1 printed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appointment {
    pub title: String,
    /// Start, epoch ms (UTC).
    pub start: i64,
    /// Duration in whole minutes (`[int]$a.Duration.TotalMinutes`).
    pub min: i64,
    pub all_day: bool,
    pub loc: String,
    /// Display name of its calendar.
    pub cal: String,
}

/// Waits up to [`WAIT`] for `op`, then takes its result on this thread (the results are not
/// `Send`; only the completion is signalled across).
fn wait<T: RuntimeType + 'static>(op: windows::core::Result<IAsyncOperation<T>>) -> Option<T> {
    let op = op.ok()?;
    let (tx, rx) = mpsc::channel();
    op.when(move |r| {
        let _ = tx.send(r.is_ok());
    })
    .ok()?;
    match rx.recv_timeout(WAIT) {
        Ok(true) => op.GetResults().ok(),
        Ok(false) => None,
        Err(_) => {
            let _ = op.Cancel();
            None
        }
    }
}

/// Appointments starting in `[from_ms, from_ms + days)`, without Windows' own weather /
/// suggestion feeds and without cancelled meetings. `None` when the store cannot be opened (no
/// access, calendar service missing): the page shows "Windows Takvimi okunamadı".
pub fn read_appointments(from_ms: i64, days: i64) -> Option<Vec<Appointment>> {
    // The sync thread is fresh; join the multithreaded apartment for its (short) lifetime and
    // leave it again afterwards, so COM may unload the store's libraries once they are unused.
    // RPC_E_CHANGED_MODE means the thread already is in another apartment: nothing to undo.
    // SAFETY: plain COM initialisation of the current thread.
    let joined = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    // Every WinRT object is created and dropped inside `read`, before the apartment is left.
    let out = read(from_ms, days);
    if joined {
        // SAFETY: balances the successful CoInitializeEx above on the same thread.
        unsafe { CoUninitialize() };
    }
    out
}

fn read(from_ms: i64, days: i64) -> Option<Vec<Appointment>> {
    let store = wait(AppointmentManager::RequestStoreAsync(AppointmentStoreAccessType::AllCalendarsReadOnly))?;
    let cals = wait(store.FindAppointmentCalendarsAsync())?;
    let mut names = Vec::new();
    for c in &cals {
        if let (Ok(id), Ok(name)) = (c.LocalId(), c.DisplayName()) {
            names.push((id.to_string_lossy(), name.to_string_lossy()));
        }
    }
    let opts = FindAppointmentsOptions::new().ok()?;
    // Only what the island shows: fetching every property costs the store real time.
    if let Ok(fetch) = opts.FetchProperties() {
        for p in [
            AppointmentProperties::Subject(),
            AppointmentProperties::StartTime(),
            AppointmentProperties::Duration(),
            AppointmentProperties::Location(),
            AppointmentProperties::OnlineMeetingLink(),
            AppointmentProperties::AllDay(),
            AppointmentProperties::IsCanceledMeeting(),
        ]
        .into_iter()
        .flatten()
        {
            let _ = fetch.Append(&p);
        }
    }
    let start = DateTime { universal_time: from_ms * 10_000 + EPOCH_TICKS };
    let len = TimeSpan { duration: days * 86_400 * 10_000_000 };
    let list = wait(store.FindAppointmentsAsyncWithOptions(start, len, &opts))?;
    let mut out = Vec::new();
    for a in &list {
        let cal_id = a.CalendarId().map(|h| h.to_string_lossy()).unwrap_or_default();
        let cal = names.iter().find(|(id, _)| *id == cal_id).map(|(_, n)| n.clone()).unwrap_or_default();
        // Windows' built-in weather / suggestion feeds (calendar.ps1 `-match '^(weather|gleam)-'`,
        // case-insensitive like every PowerShell -match)
        let lc = cal.to_lowercase();
        if lc.starts_with("weather-") || lc.starts_with("gleam-") || a.IsCanceledMeeting().unwrap_or(false) {
            continue;
        }
        let Ok(t) = a.StartTime() else { continue };
        out.push(Appointment {
            title: a.Subject().map(|h| h.to_string_lossy()).unwrap_or_default(),
            start: (t.universal_time - EPOCH_TICKS).div_euclid(10_000),
            min: a.Duration().map_or(0, |d| d.duration / 600_000_000),
            all_day: a.AllDay().unwrap_or(false),
            loc: adacik_core::calendar::with_call(
                &a.Location().map(|h| h.to_string_lossy()).unwrap_or_default(),
                &a.OnlineMeetingLink().map(|h| h.to_string_lossy()).unwrap_or_default(),
            ),
            cal,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads this machine's calendar (read-only). Ignored by default: it depends on the
    /// accounts and the privacy settings of the PC it runs on.
    #[test]
    #[ignore]
    fn reads_the_store() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        let t = std::time::Instant::now();
        let r = read_appointments(now - 31 * 86_400_000, 151);
        eprintln!("store: {:?} appointments in {:?}", r.as_ref().map(Vec::len), t.elapsed());
    }
}
