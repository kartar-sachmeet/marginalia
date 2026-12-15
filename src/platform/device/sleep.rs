//! Suspends the tablet and notices when it wakes.
//!
//! Sleep goes through `systemctl suspend`, so the rM2's own sleep hooks run
//! (they take Wi-Fi down and bring it back). Waking is noticed from the clocks
//! rather than from the button press, which can arrive late or not at all:
//! `CLOCK_BOOTTIME` keeps counting while suspended and `CLOCK_MONOTONIC` stops,
//! so the gap between them grows by exactly the time spent asleep.

use std::process::Command;
use std::time::Duration;

/// A jump in time spent suspended that means the tablet really slept.
const SLEPT_AT_LEAST: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct Sleep {
    /// Time spent suspended so far when sleep was requested; `None` while awake.
    suspended_before: Option<Duration>,
}

impl Sleep {
    /// Asks systemd to suspend. Returns at once; [`Sleep::woke`] reports the wake.
    pub fn start(&mut self) {
        self.suspended_before = Some(time_spent_suspended());
        let spawned = std::thread::Builder::new().name("suspend".into()).spawn(|| match Command::new("systemctl").arg("suspend").status() {
            Ok(status) if status.success() => eprintln!("marginalia: going to sleep"),
            Ok(status) => eprintln!("marginalia: systemctl suspend failed ({status}); staying on the lock screen"),
            Err(error) => eprintln!("marginalia: could not run systemctl suspend: {error}"),
        });
        if let Err(error) = spawned {
            eprintln!("marginalia: could not start sleeping: {error}");
        }
    }

    /// True once after the tablet has been asleep and woken again.
    pub fn woke(&mut self) -> bool {
        let Some(before) = self.suspended_before else { return false };
        let slept = time_spent_suspended().saturating_sub(before);
        if slept < SLEPT_AT_LEAST {
            return false;
        }
        eprintln!("marginalia: woke after {} s asleep", slept.as_secs());
        self.suspended_before = None;
        true
    }
}

fn time_spent_suspended() -> Duration {
    clock(libc::CLOCK_BOOTTIME).saturating_sub(clock(libc::CLOCK_MONOTONIC))
}

fn clock(id: libc::clockid_t) -> Duration {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `now` is a valid timespec for clock_gettime to fill in.
    unsafe { libc::clock_gettime(id, &mut now) };
    Duration::new(now.tv_sec as u64, now.tv_nsec as u32)
}
