use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{
    CreateWaitableTimerExW, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
    TIMER_ALL_ACCESS,
};

/// Time since the start of a session in 100 ns ticks.
#[derive(Clone, Copy)]
pub struct Clock {
    freq: u128,
    start: u128,
}

impl Clock {
    pub fn new() -> Self {
        let (mut f, mut s) = (1i64, 0i64);
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
            let _ = QueryPerformanceCounter(&mut s);
        }
        let freq = f.max(1) as u128;
        Self { freq, start: s as u128 * 10_000_000 / freq }
    }

    pub fn now(&self) -> u64 {
        let mut n = 0i64;
        unsafe {
            let _ = QueryPerformanceCounter(&mut n);
        }
        (n as u128 * 10_000_000 / self.freq).saturating_sub(self.start) as u64
    }

    /// WASAPI stamps its buffers with the same counter, already in 100 ns ticks.
    pub fn from_device(&self, t: u64) -> Option<u64> {
        let at = (t as u128).checked_sub(self.start)? as u64;
        (at <= self.now() + 1_000_000).then_some(at)
    }
}

/// Sleeps precisely without raising the system timer rate and without spinning.
pub struct Sleeper(Option<HANDLE>);

impl Sleeper {
    pub fn new() -> Self {
        Self(unsafe {
            CreateWaitableTimerExW(None, None, CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS.0).ok()
        })
    }

    /// True if `other` was signalled before the time was up.
    pub fn wait_or(&self, ticks: u64, other: HANDLE) -> bool {
        if let (Some(h), true) = (self.0, ticks > 0) {
            let due = -(ticks.min(10_000_000) as i64);
            unsafe {
                if SetWaitableTimer(h, &due, 0, None, None, false).is_ok() {
                    return WaitForMultipleObjects(&[other, h], false, 1000) == WAIT_OBJECT_0;
                }
            }
        }
        self.wait(ticks);
        false
    }

    pub fn wait(&self, ticks: u64) {
        if ticks == 0 {
            return;
        }
        if let Some(h) = self.0 {
            let due = -(ticks.min(10_000_000) as i64);
            unsafe {
                if SetWaitableTimer(h, &due, 0, None, None, false).is_ok() {
                    WaitForSingleObject(h, 1000);
                    return;
                }
            }
        }
        std::thread::sleep(std::time::Duration::from_nanos(ticks * 100));
    }
}

impl Drop for Sleeper {
    fn drop(&mut self) {
        if let Some(h) = self.0.take() {
            unsafe {
                let _ = CloseHandle(h);
            }
        }
    }
}

/// Which frame of an even `fps` grid is due.
pub struct Pace {
    fps: u64,
    origin: u64,
    next: u64,
}

impl Pace {
    pub fn new(fps: u32, now: u64) -> Self {
        Self { fps: fps.max(1) as u64, origin: now, next: 0 }
    }

    pub fn due(&self) -> u64 {
        self.origin + self.next * 10_000_000 / self.fps
    }

    /// Takes the frame that is due and returns its time stamp with the number of skipped ones.
    /// Stamps stay on the grid, so the video plays evenly even if a frame was encoded late.
    pub fn take(&mut self, now: u64) -> (u64, u64) {
        let newest = now.saturating_sub(self.origin) * self.fps / 10_000_000;
        // One late frame is caught up, more than that would only pile up work.
        let skipped = newest.saturating_sub(self.next + 1);
        self.next += skipped;
        let pts = self.due();
        self.next += 1;
        (pts, skipped)
    }
}

#[cfg(test)]
mod tests {
    use super::Pace;

    #[test]
    fn frames_stay_on_the_grid() {
        let mut p = Pace::new(60, 1000);
        for n in 0..36_000u64 {
            assert_eq!(p.due(), 1000 + n * 10_000_000 / 60);
            let late = if n % 7 == 0 { 40_000 } else { 0 };
            let (pts, skipped) = p.take(p.due() + late);
            assert_eq!((pts, skipped), (1000 + n * 10_000_000 / 60, 0));
        }
    }

    #[test]
    fn a_stall_skips_frames_instead_of_piling_up() {
        let mut p = Pace::new(100, 0);
        p.take(0);
        let (pts, skipped) = p.take(5_000_000);
        assert_eq!(skipped, 48);
        assert_eq!(pts, 4_900_000);
        assert_eq!(p.due(), 5_000_000);
    }
}
