//! A single idle-system assertion for the live resident, never the display.

#[cfg(all(target_os = "macos", not(test)))]
mod macos;

#[cfg(any(target_os = "macos", test))]
const IDLE_GRACE: std::time::Duration = std::time::Duration::from_mins(1);

#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
struct Quiet {
    release_at: Option<tokio::time::Instant>,
}

#[cfg(any(target_os = "macos", test))]
impl Quiet {
    fn observe(&mut self, needed: bool, held: bool, now: tokio::time::Instant) {
        if needed || !held {
            self.release_at = None;
        } else {
            self.release_at.get_or_insert_with(|| now + IDLE_GRACE);
        }
    }
}

#[derive(Default)]
pub(super) struct Power {
    #[cfg(all(target_os = "macos", not(test)))]
    assertion: macos::Assertion,
    #[cfg(all(target_os = "macos", not(test)))]
    quiet: Quiet,
}

impl Power {
    pub(super) fn reconcile(&mut self, needed: bool, diagnostic: &mut dyn std::io::Write) {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            self.quiet
                .observe(needed, self.assertion.held(), tokio::time::Instant::now());
            if needed {
                self.assertion.reconcile(true, diagnostic);
            }
        }
        #[cfg(any(not(target_os = "macos"), test))]
        let _ = (needed, diagnostic);
    }

    pub(super) async fn wait_idle(&self) {
        #[cfg(all(target_os = "macos", not(test)))]
        if let Some(deadline) = self.quiet.release_at {
            tokio::time::sleep_until(deadline).await;
            return;
        }
        std::future::pending().await
    }

    pub(super) fn release(&mut self, diagnostic: &mut dyn std::io::Write) {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            self.quiet.release_at = None;
            self.assertion.reconcile(false, diagnostic);
        }
        #[cfg(any(not(target_os = "macos"), test))]
        let _ = diagnostic;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_work_renews_the_idle_grace() {
        let mut quiet = Quiet::default();
        let start = tokio::time::Instant::now();
        let halfway = start + IDLE_GRACE / 2;
        quiet.observe(false, false, start);
        assert_eq!(quiet.release_at, None, "no assertion to release");
        quiet.observe(false, true, start);
        quiet.observe(false, true, halfway);
        assert_eq!(quiet.release_at, Some(start + IDLE_GRACE));
        quiet.observe(true, true, halfway);
        assert_eq!(quiet.release_at, None, "a handoff cancels release");
        quiet.observe(false, true, halfway);
        assert_eq!(quiet.release_at, Some(halfway + IDLE_GRACE));
    }
}
