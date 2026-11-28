//! KST market timeline (design §6, abuji contracts §7.1).
//!
//! Same-day-flat phases in KST (UTC+9):
//!
//! | Phase | KST window | Behavior |
//! |---|---|---|
//! | [`KstMarketPhase::PreOpen`] | `< 07:45` | briefing only, no picks yet |
//! | [`KstMarketPhase::Active`] | `07:45:00..15:09:59` | new BUY/ROTATE pick generation allowed |
//! | [`KstMarketPhase::Locked`] | `15:10:00..15:19:59` | new BUY/ROTATE picks locked (`LOCKED`) |
//! | [`KstMarketPhase::EodFlat`] | `15:20:00..15:34:59` | picks `EXPIRED` + clearance review alerts |
//! | [`KstMarketPhase::Scored`] | `>= 15:35:00` | forward scoring executes (`SCORED`) |
//!
//! Zero order surface: phases gate *recommendations*, never orders.

use chrono::{DateTime, Datelike, FixedOffset, Timelike, Utc};
use serde::{Deserialize, Serialize};

/// KST offset (`UTC+9`).
pub const KST_OFFSET_SEC: i32 = 9 * 3600;

/// KST boundary seconds-of-day: 07:45:00.
const ACTIVE_FROM: u32 = 7 * 3600 + 45 * 60;
/// KST boundary seconds-of-day: 15:10:00 (new-pick lock).
const LOCKED_FROM: u32 = 15 * 3600 + 10 * 60;
/// KST boundary seconds-of-day: 15:20:00 (EOD flat).
const EOD_FLAT_FROM: u32 = 15 * 3600 + 20 * 60;
/// KST boundary seconds-of-day: 15:35:00 (forward scoring).
const SCORED_FROM: u32 = 15 * 3600 + 35 * 60;
/// Regular cash session open, 09:00:00 KST.
const REGULAR_OPEN_FROM: u32 = 9 * 3600;
/// Regular cash session close, 15:30:00 KST (exclusive).
const REGULAR_CLOSE_AT: u32 = 15 * 3600 + 30 * 60;
/// Clearance-alert window start, 15:15:00 KST (design: 15:18 burst midpoint).
const EOD_ALERT_WINDOW_FROM: u32 = 15 * 3600 + 15 * 60;

/// The five KST market phases of the same-day-flat design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KstMarketPhase {
    /// `< 07:45` KST — pre-open; briefing only, no picks yet.
    PreOpen,
    /// `07:45:00..15:09:59` KST — live session; new picks allowed.
    Active,
    /// `15:10:00..15:19:59` KST — new BUY/ROTATE pick generation locked.
    Locked,
    /// `15:20:00..15:34:59` KST — same-day flat: picks `EXPIRED` + clearance review.
    EodFlat,
    /// `>= 15:35:00` KST — forward scoring executes.
    Scored,
}

impl KstMarketPhase {
    /// True only in [`KstMarketPhase::Active`] — the single phase in which
    /// new BUY/ROTATE recommendations may be generated (`15:10` lock rule).
    pub fn allows_pick_generation(self) -> bool {
        self == KstMarketPhase::Active
    }

    /// True when today's picks are frozen (locked or later in the day).
    pub fn is_locked_or_later(self) -> bool {
        matches!(
            self,
            KstMarketPhase::Locked | KstMarketPhase::EodFlat | KstMarketPhase::Scored
        )
    }

    /// Classification from KST seconds since midnight (`0..=86399`).
    pub fn from_secs_of_day(secs: u32) -> Self {
        if secs < ACTIVE_FROM {
            KstMarketPhase::PreOpen
        } else if secs < LOCKED_FROM {
            KstMarketPhase::Active
        } else if secs < EOD_FLAT_FROM {
            KstMarketPhase::Locked
        } else if secs < SCORED_FROM {
            KstMarketPhase::EodFlat
        } else if secs <= 86_399 {
            KstMarketPhase::Scored
        } else {
            KstMarketPhase::PreOpen
        }
    }
}

/// KST wall-clock fields extracted from a UTC instant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KstClock {
    /// Seconds since KST midnight (`0..=86399`).
    pub secs_of_day: u32,
    /// Days since Monday (0=Mon..6=Sun) in KST.
    pub days_from_monday: u32,
    /// KST date, compact `YYYYMMDD`.
    pub date_compact: String,
}

impl KstClock {
    /// Converts a UTC instant into KST wall-clock fields.
    pub fn from_utc(utc: DateTime<Utc>) -> Self {
        let offset = FixedOffset::east_opt(KST_OFFSET_SEC).expect("fixed offset +9h");
        let kst = utc.with_timezone(&offset);
        Self {
            secs_of_day: kst.hour() * 3600 + kst.minute() * 60 + kst.second(),
            days_from_monday: kst.weekday().num_days_from_monday(),
            date_compact: format!("{:04}{:02}{:02}", kst.year(), kst.month(), kst.day()),
        }
    }

    /// The market phase for this KST time of day.
    pub fn phase(&self) -> KstMarketPhase {
        KstMarketPhase::from_secs_of_day(self.secs_of_day)
    }
}

/// Classifies a UTC instant into the KST market phase.
pub fn kst_phase_at(utc: DateTime<Utc>) -> KstMarketPhase {
    KstClock::from_utc(utc).phase()
}

/// Returns `true` when the KST wall-clock date is a Monday..=Friday trading weekday.
pub fn is_krx_trading_day_kst(utc: DateTime<Utc>) -> bool {
    KstClock::from_utc(utc).days_from_monday < 5
}

/// `true` on a KST weekday while `09:00:00 <= clock < 15:30:00`.
///
/// This is the regular cash session. It does not gate recommendations.
pub fn regular_session_open_at(utc: DateTime<Utc>) -> bool {
    if !is_krx_trading_day_kst(utc) {
        return false;
    }
    let secs = KstClock::from_utc(utc).secs_of_day;
    (REGULAR_OPEN_FROM..REGULAR_CLOSE_AT).contains(&secs)
}

/// Input accepted by [`is_pick_generation_allowed`] (`DateTime<Utc>` or [`KstMarketPhase`]).
pub trait PickGenerationInput {
    /// Returns `true` when pick generation is permitted for this input.
    fn allows_pick_generation(self) -> bool;
}

impl PickGenerationInput for KstMarketPhase {
    fn allows_pick_generation(self) -> bool {
        self.allows_pick_generation()
    }
}

impl PickGenerationInput for DateTime<Utc> {
    fn allows_pick_generation(self) -> bool {
        is_krx_trading_day_kst(self) && kst_phase_at(self).allows_pick_generation()
    }
}

impl PickGenerationInput for &DateTime<Utc> {
    fn allows_pick_generation(self) -> bool {
        (*self).allows_pick_generation()
    }
}

/// `true` only when pick generation is allowed (KST trading weekday + [`KstMarketPhase::Active`]).
pub fn is_pick_generation_allowed<T: PickGenerationInput>(input: T) -> bool {
    input.allows_pick_generation()
}

/// `true` inside the `15:15:00..15:19:59` KST clearance-alert window
/// (design §6: the `15:18` clearance alert / round-trip guidance burst).
///
/// This flag is independent of [`is_pick_generation_allowed`]: the window
/// spans the tail of [`KstMarketPhase::Active`] and all of
/// [`KstMarketPhase::Locked`].
pub fn is_eod_alert_window(utc: DateTime<Utc>) -> bool {
    if !is_krx_trading_day_kst(utc) {
        return false;
    }
    let c = KstClock::from_utc(utc);
    (EOD_ALERT_WINDOW_FROM..LOCKED_FROM.max(EOD_FLAT_FROM)).contains(&c.secs_of_day)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-27 is a Friday. Builds a UTC instant from KST wall time.
    fn kst(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(&format!("2026-11-27T{:02}:{:02}:{:02}+09:00", h, m, s))
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn phases_follow_kst_boundaries() {
        assert_eq!(kst_phase_at(kst(7, 44, 59)), KstMarketPhase::PreOpen);
        assert_eq!(kst_phase_at(kst(7, 45, 0)), KstMarketPhase::Active);
        assert_eq!(kst_phase_at(kst(12, 0, 0)), KstMarketPhase::Active);
        assert_eq!(kst_phase_at(kst(15, 9, 59)), KstMarketPhase::Active);
        assert_eq!(kst_phase_at(kst(15, 10, 0)), KstMarketPhase::Locked);
        assert_eq!(kst_phase_at(kst(15, 19, 59)), KstMarketPhase::Locked);
        assert_eq!(kst_phase_at(kst(15, 20, 0)), KstMarketPhase::EodFlat);
        assert_eq!(kst_phase_at(kst(15, 34, 59)), KstMarketPhase::EodFlat);
        assert_eq!(kst_phase_at(kst(15, 35, 0)), KstMarketPhase::Scored);
        assert_eq!(kst_phase_at(kst(23, 59, 59)), KstMarketPhase::Scored);
        // After KST midnight the new day starts in PreOpen (07:45 boundary).
        assert_eq!(kst_phase_at(kst(0, 0, 0)), KstMarketPhase::PreOpen);
        assert_eq!(kst_phase_at(kst(3, 0, 0)), KstMarketPhase::PreOpen);
    }

    #[test]
    fn pick_generation_only_in_active() {
        for (h, m, s, expected) in [
            (7, 44, 59, false),
            (7, 45, 0, true),
            (9, 0, 0, true),
            (15, 9, 59, true),
            (15, 10, 0, false),
            (15, 20, 0, false),
            (15, 35, 0, false),
        ] {
            assert_eq!(
                is_pick_generation_allowed(kst_phase_at(kst(h, m, s))),
                expected,
                "at {h:02}:{m:02}:{s:02} KST"
            );
        }
    }

    #[test]
    fn eod_alert_window_covers_15_15_to_15_20() {
        assert!(!is_eod_alert_window(kst(15, 14, 59)));
        assert!(is_eod_alert_window(kst(15, 15, 0)));
        assert!(is_eod_alert_window(kst(15, 18, 0)));
        assert!(is_eod_alert_window(kst(15, 19, 59)));
        assert!(!is_eod_alert_window(kst(15, 20, 0)));
        assert!(!is_eod_alert_window(kst(12, 0, 0)));
    }

    #[test]
    fn kst_clock_utc_crossing_next_day() {
        // 2026-11-27T01:30 KST = 2026-11-26T16:30 UTC.
        let utc = DateTime::parse_from_rfc3339("2026-11-26T16:30:00Z").unwrap();
        let c = KstClock::from_utc(utc.with_timezone(&Utc));
        assert_eq!(c.date_compact, "20261127");
        assert_eq!(c.secs_of_day, 3600 + 30 * 60);
        assert_eq!(c.phase(), KstMarketPhase::PreOpen);
        // 00:00:00 KST Friday.
        let utc = DateTime::parse_from_rfc3339("2026-11-26T15:00:00Z").unwrap();
        let c = KstClock::from_utc(utc.with_timezone(&Utc));
        assert_eq!(c.date_compact, "20261127");
        assert_eq!(c.days_from_monday, 4);
    }

    #[test]
    fn serde_phase_round_trip() {
        let json = serde_json::to_string(&KstMarketPhase::EodFlat).unwrap();
        assert_eq!(json, r#""eod_flat""#);
        let back: KstMarketPhase = serde_json::from_str(&json).unwrap();
        assert_eq!(back, KstMarketPhase::EodFlat);
    }

    #[test]
    fn weekend_blocks_pick_generation_at_10am_kst() {
        let fri = DateTime::parse_from_rfc3339("2026-11-27T10:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        let sat = DateTime::parse_from_rfc3339("2026-11-28T10:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        let sun = DateTime::parse_from_rfc3339("2026-11-29T10:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc);
        let mon = DateTime::parse_from_rfc3339("2026-11-30T10:00:00+09:00")
            .unwrap()
            .with_timezone(&Utc);

        assert!(is_krx_trading_day_kst(fri));
        assert!(!is_krx_trading_day_kst(sat));
        assert!(!is_krx_trading_day_kst(sun));
        assert!(is_krx_trading_day_kst(mon));
        assert!(!regular_session_open_at(kst(8, 59, 59)));
        assert!(regular_session_open_at(kst(9, 0, 0)));
        assert!(regular_session_open_at(kst(15, 29, 59)));
        assert!(!regular_session_open_at(kst(15, 30, 0)));

        assert!(is_pick_generation_allowed(fri));
        assert!(!is_pick_generation_allowed(sat));
        assert!(!is_pick_generation_allowed(sun));
        assert!(is_pick_generation_allowed(mon));
    }
}
