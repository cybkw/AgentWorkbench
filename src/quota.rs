use std::collections::HashMap;
use std::env;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, Sender};

use rune::{Tx, Waker};
use serde_json::Value;

use crate::agent_status::Agent;
use crate::codex_preflight;
use crate::conpty::CodexHome;

const REFRESH_INTERVAL_SECS: f64 = 5.0 * 60.0;
const FIVE_HOURS: u64 = 5 * 60;
const WEEK: u64 = 7 * 24 * 60;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum QuotaAccount {
    Codex(CodexHome),
    Antigravity,
}

impl QuotaAccount {
    pub fn for_agent(agent: Agent, home: &CodexHome) -> Option<Self> {
        match agent {
            Agent::Codex => Some(Self::Codex(home.clone())),
            Agent::Antigravity => Some(Self::Antigravity),
            _ => None,
        }
    }

    fn read(&self, cwd: &Path) -> Option<Quota> {
        match self {
            Self::Codex(home) => parse_codex(&codex_preflight::read_rate_limits(home, cwd).ok()?),
            Self::Antigravity => {
                parse_antigravity(&codex_preflight::read_antigravity_usage(cwd).ok()?)
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Quota {
    short: Option<(u64, u8)>,
    week: Option<u8>,
    resets: [Option<u64>; 2],
}

const EPOCH: u64 = 11_644_473_600;
fn utc_seconds(value: &str) -> Option<u64> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::SystemTimeToFileTime,
    };
    let utc = value.strip_suffix('Z')?;
    let (raw, fraction) = utc.split_once('.').unwrap_or((utc, ""));
    if raw.len() != 19
        || !fraction.bytes().all(|b| b.is_ascii_digit())
        || !raw.bytes().zip(b"0000-00-00T00:00:00").all(|(c, mask)| {
            if *mask == b'0' {
                c.is_ascii_digit()
            } else {
                c == *mask
            }
        })
    {
        return None;
    }
    let input = SYSTEMTIME {
        wYear: raw[..4].parse().ok()?,
        wMonth: raw[5..7].parse().ok()?,
        wDay: raw[8..10].parse().ok()?,
        wHour: raw[11..13].parse().ok()?,
        wMinute: raw[14..16].parse().ok()?,
        wSecond: raw[17..].parse().ok()?,
        ..Default::default()
    };
    let mut ft = FILETIME::default();
    // SAFETY: Both buffers have the Win32 layout and remain valid for the call.
    if unsafe { SystemTimeToFileTime(&input, &mut ft) } == 0 {
        return None;
    }
    let ticks = (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime);
    (ticks / 10_000_000).checked_sub(EPOCH)
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalReset {
    pub full: String,
    pub compact: String,
}

fn local_reset(epoch: u64, weekly: bool) -> Option<LocalReset> {
    use windows_sys::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    let ticks = epoch.checked_add(EPOCH)?.checked_mul(10_000_000)?;
    let file = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    // SAFETY: null selects the current Windows time zone. All other pointers refer to live buffers.
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    let time = format!("{:02}:{:02}", local.wHour, local.wMinute);
    Some(LocalReset {
        full: format!(
            "{:04}-{:02}-{:02} {time}",
            local.wYear, local.wMonth, local.wDay
        ),
        compact: if weekly {
            format!("{:02}日 {time}", local.wDay)
        } else {
            time
        },
    })
}

#[derive(Clone)]
pub struct QuotaPeriod {
    pub name: String,
    pub remaining: Option<u8>,
    pub reset: Option<LocalReset>,
}

impl QuotaPeriod {
    pub fn amount(&self) -> String {
        self.remaining
            .map_or_else(|| "—".into(), |n| format!("{n}%"))
    }

    pub fn summary(&self) -> String {
        format!("{} {}", self.name, self.amount())
    }

    pub fn detail(&self) -> String {
        match &self.reset {
            Some(reset) => format!("本地重置时间 {}", reset.full),
            None if self.remaining.is_none() => "未提供该周期额度".into(),
            None => String::new(),
        }
    }
}

impl Quota {
    fn labels(self) -> [QuotaPeriod; 2] {
        let minutes = self.short.map_or(FIVE_HOURS, |(minutes, _)| minutes);
        let period = if minutes.is_multiple_of(60) {
            format!("{}h", minutes / 60)
        } else {
            format!("{minutes}m")
        };
        let now = unix_now();
        let [short, week] = self.resets.map(|t| t.filter(|t| *t > now));
        [
            QuotaPeriod {
                name: period,
                remaining: self.short.map(|(_, value)| value),
                reset: short.and_then(|t| local_reset(t, false)),
            },
            QuotaPeriod {
                name: "7d".into(),
                remaining: self.week,
                reset: week.and_then(|t| local_reset(t, true)),
            },
        ]
    }
}

fn parse_codex(response: &Value) -> Option<Quota> {
    let shared = response
        .pointer("/result/rateLimitsByLimitId/codex")
        .filter(|value| !value.is_null())
        .or_else(|| {
            response.pointer("/result/rateLimits").filter(|value| {
                value
                    .get("limitId")
                    .and_then(Value::as_str)
                    .is_none_or(|id| id == "codex")
            })
        })?;
    let mut quota = Quota {
        short: None,
        week: None,
        resets: [None; 2],
    };
    for name in ["primary", "secondary"] {
        let Some(window) = shared.get(name) else {
            continue;
        };
        let Some((minutes, used)) = window
            .get("windowDurationMins")
            .and_then(Value::as_u64)
            .zip(window.get("usedPercent").and_then(Value::as_f64))
        else {
            continue;
        };
        let remaining = (100.0 - used).clamp(0.0, 100.0).round() as u8;
        let reset = window.get("resetsAt").and_then(Value::as_u64);
        if minutes == WEEK {
            quota.resets[1] = reset;
            quota.week = Some(remaining);
        } else if minutes > 0
            && minutes < WEEK
            && quota.short.is_none_or(|(current, _)| minutes < current)
        {
            quota.short = Some((minutes, remaining));
            quota.resets[0] = reset;
        }
    }
    (quota.short.is_some() || quota.week.is_some()).then_some(quota)
}

fn parse_antigravity(response: &Value) -> Option<Quota> {
    if response.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return None;
    }
    let groups = response.pointer("/command/data/groups")?.as_array()?;
    let buckets = groups
        .iter()
        .filter_map(|group| group.get("buckets").and_then(Value::as_array))
        .flatten();
    let mut available = [None::<f64>; 2];
    let mut resets = [None; 2];
    for bucket in buckets {
        if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let target = match bucket.get("window").and_then(Value::as_str) {
            Some("5h") => 0,
            Some("weekly") => 1,
            _ => continue,
        };
        if let Some(fraction) = bucket.get("remaining_fraction").and_then(Value::as_f64)
            && (0.0..=1.0).contains(&fraction)
        {
            let reset = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(utc_seconds);
            if available[target].is_none_or(|n| fraction < n) {
                available[target] = Some(fraction);
                resets[target] = reset;
            } else if available[target] == Some(fraction) {
                resets[target] = resets[target].into_iter().chain(reset).min();
            }
        }
    }
    let [short, week] = available.map(|n| n.map(|v| (v * 100.).round() as u8));
    let quota = Quota {
        resets,
        short: short.map(|remaining| (FIVE_HOURS, remaining)),
        week,
    };
    (quota.short.is_some() || quota.week.is_some()).then_some(quota)
}

#[derive(Default)]
struct Entry {
    latest: Option<(Quota, String)>,
    pending: bool,
    failed: bool,
    next_refresh: Option<f64>,
}

#[derive(Clone)]
pub struct QuotaLabel {
    pub scope: &'static str,
    pub periods: Option<[QuotaPeriod; 2]>,
    pub update: String,
}

impl QuotaLabel {
    pub fn help(&self) -> String {
        let mut help = self.scope.to_owned();
        if let Some(periods) = &self.periods {
            for period in periods {
                help.push('\n');
                help.push_str(&period.summary());
                let detail = period.detail();
                if !detail.is_empty() {
                    help.push_str("  ·  ");
                    help.push_str(&detail);
                }
            }
        }
        help.push('\n');
        help.push_str(&self.update);
        help
    }
}

impl Entry {
    fn finish(&mut self, value: Option<Quota>, now: f64) {
        self.pending = false;
        self.failed = value.is_none();
        if let Some(quota) = value {
            self.latest = Some((quota, crate::platform::local_timestamp()));
        }
        let until = value.and_then(|q| {
            q.resets
                .into_iter()
                .flatten()
                .filter_map(|t| t.checked_sub(unix_now()))
                .min()
        });
        self.next_refresh = Some(
            now + until.map_or(REFRESH_INTERVAL_SECS, |s| {
                (s as f64 + 1.).min(REFRESH_INTERVAL_SECS)
            }),
        );
    }

    fn label(&self, account: &QuotaAccount) -> Option<QuotaLabel> {
        if let Some((quota, updated)) = &self.latest {
            let scope = match account {
                QuotaAccount::Codex(_) => "账号共享剩余额度",
                QuotaAccount::Antigravity => "账号模型组中各周期最低的剩余额度",
            };
            let status = if self.failed {
                " · 刷新失败，显示上次结果"
            } else {
                ""
            };
            Some(QuotaLabel {
                scope,
                periods: Some(quota.labels()),
                update: format!("更新于 {updated}{status}"),
            })
        } else if self.failed {
            Some(QuotaLabel {
                scope: "额度暂不可用",
                periods: None,
                update: "暂时无法读取账号额度".to_owned(),
            })
        } else {
            None
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
type RefreshResult = (QuotaAccount, Option<Quota>);

pub struct QuotaRefresh {
    active: Option<(u64, QuotaAccount)>,
    entries: HashMap<QuotaAccount, Entry>,
    send: Sender<RefreshResult>,
    receive: Receiver<RefreshResult>,
}

impl Default for QuotaRefresh {
    fn default() -> Self {
        let (send, receive) = mpsc::channel();
        Self {
            active: None,
            entries: HashMap::new(),
            send,
            receive,
        }
    }
}

impl QuotaRefresh {
    #[cfg(test)]
    pub fn example(&mut self, id: u64, account: QuotaAccount, short: Option<u8>) {
        let now = unix_now();
        self.active = Some((id, account.clone()));
        self.entries.entry(account).or_default().finish(
            Some(Quota {
                short: short.map(|value| (FIVE_HOURS, value)),
                week: Some(73),
                resets: [short.map(|_| now + 7500), Some(now + 180000)],
            }),
            0.,
        );
    }
    pub fn exhausted(&self) -> impl Iterator<Item = (&QuotaAccount, bool)> {
        self.entries.iter().filter_map(|(account, entry)| {
            let q = entry.latest.as_ref()?.0;
            Some((
                account,
                matches!(q.short, Some((_, 0))) || q.week == Some(0),
            ))
        })
    }
    pub fn label(&self, session: u64, account: &QuotaAccount) -> Option<QuotaLabel> {
        let (active_session, active_account) = self.active.as_ref()?;
        if session != *active_session || account != active_account {
            return None;
        }
        self.entries.get(account)?.label(account)
    }

    pub fn poll(
        &mut self,
        selected: Option<(u64, QuotaAccount)>,
        now: f64,
        wake: &Waker,
        tx: &mut Tx,
    ) -> bool {
        let switched = self.active != selected;
        self.active = selected;
        let active = self.active.as_ref().map(|(_, account)| account);
        let mut completed_active = false;
        while let Ok((account, quota)) = self.receive.try_recv() {
            completed_active |= active == Some(&account);
            if let Some(entry) = self.entries.get_mut(&account) {
                entry.finish(quota, now);
            }
        }
        let Some(account) = active else {
            return switched;
        };
        let entry = self.entries.entry(account.clone()).or_default();
        let due = entry.next_refresh.is_none_or(|deadline| deadline <= now);
        let mut changed = switched || completed_active;
        if !entry.pending && (due || (switched && !completed_active)) {
            let account = account.clone();
            let result = self.send.clone();
            let wake = wake.clone();
            entry.pending = std::thread::Builder::new()
                .name("workbench-quota".into())
                .spawn(move || {
                    let quota = env::var_os("USERPROFILE")
                        .map(std::path::PathBuf::from)
                        .filter(|path| path.is_absolute())
                        .or_else(|| env::current_dir().ok())
                        .and_then(|cwd| account.read(&cwd));
                    if result.send((account, quota)).is_ok() {
                        wake();
                    }
                })
                .is_ok();
            if !entry.pending {
                entry.finish(None, now);
                changed = true;
            }
        }
        if !entry.pending
            && let Some(deadline) = entry.next_refresh
        {
            tx.wake_at(deadline);
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn codex_uses_shared_bucket_and_classifies_by_window_duration() {
        let quotas = json!({"result": {
            "rateLimits": {"limitId": "codex_other", "primary": {"windowDurationMins": 300, "usedPercent": 2}},
            "rateLimitsByLimitId": {"codex": {
                "primary": {"windowDurationMins": 10080, "usedPercent": 88},
                "secondary": {"windowDurationMins": 300, "usedPercent": 90}
            }}
        }});
        assert_eq!(
            parse_codex(&quotas).unwrap().labels().map(|p| p.summary()),
            ["5h 10%", "7d 12%"]
        );
        let quotas = json!({"result": {"rateLimits": {
            "primary": {"windowDurationMins": 60, "usedPercent": 100}
        }}});
        assert_eq!(
            parse_codex(&quotas).unwrap().labels().map(|p| p.summary()),
            ["1h 0%", "7d —"]
        );
    }

    #[test]
    fn antigravity_summarizes_the_lowest_available_quota_per_window() {
        let usage = json!({"status": "SUCCESS", "command": {"data": {"groups": [
            {"buckets": [
                {"window": "5h", "remaining_fraction": 0.10},
                {"window": "weekly", "remaining_fraction": 0.60}
            ]},
            {"buckets": [
                {"window": "5h", "remaining_fraction": 0, "disabled": true},
                {"window": "weekly", "remaining_fraction": 0.12}
            ]}
        ]}}});
        assert_eq!(
            parse_antigravity(&usage)
                .unwrap()
                .labels()
                .map(|p| p.summary()),
            ["5h 10%", "7d 12%"]
        );
        assert!(parse_antigravity(&json!({"status": "ERROR"})).is_none());
    }

    #[test]
    fn resets_match_period_and_remaining_bucket() {
        assert_eq!(utc_seconds("1970-01-01T00:00:01Z"), Some(1));
        assert_eq!(utc_seconds("2024-02-30T20:00:00Z"), None);
        assert_eq!(utc_seconds("2026-12-28T02:28:13.000Z"), Some(1798424893));
        let usage = json!({"status":"SUCCESS","command":{"data":{"groups":[{"buckets":[
            {"window":"5h","remaining_fraction":0.7,"reset_time":"2030-01-01T00:00:00Z"},
            {"window":"5h","remaining_fraction":0.1,"reset_time":"2031-01-01T00:00:00Z"},
            {"window":"weekly","remaining_fraction":0.1,"reset_time":"invalid"}]}]}}});
        assert_eq!(
            parse_antigravity(&usage).unwrap().resets,
            [Some(1924992000), None]
        );
        let now = unix_now();
        let response = json!({"result":{"rateLimits":{"primary":{"usedPercent":5,"windowDurationMins":10080,"resetsAt":now+3600},
            "secondary":{"usedPercent":8,"windowDurationMins":300,"resetsAt":now+60}}}});
        let q = parse_codex(&response).unwrap();
        assert_eq!(q.resets, [Some(now + 60), Some(now + 3600)]);
        let mut e = Entry::default();
        e.finish(Some(q), 0.);
        let account = QuotaAccount::Codex(CodexHome::Default);
        let labels = e.label(&account).unwrap();
        let [short, week] = labels.periods.as_ref().unwrap();
        let a = short.reset.as_ref().unwrap();
        let b = week.reset.as_ref().unwrap();
        assert_eq!(a.compact, &a.full[11..]);
        assert_eq!(b.compact, format!("{}日 {}", &b.full[8..10], &b.full[11..]));
        assert!(labels.help().contains(&a.full) && labels.help().contains(&b.full));
        assert!(e.next_refresh.unwrap() <= 61.);
        e.finish(
            Some(Quota {
                resets: [Some(1), None],
                ..q
            }),
            0.,
        );
        assert_eq!(
            e.label(&account).unwrap().periods.unwrap().map(|p| p.reset),
            [None, None]
        );
    }

    #[test]
    fn missing_period_is_distinct_from_zero_and_unavailable() {
        let account = QuotaAccount::Codex(CodexHome::Default);
        let mut e = Entry::default();
        e.finish(None, 0.);
        assert!(e.label(&account).unwrap().periods.is_none());
        e.finish(
            Some(Quota {
                short: None,
                week: Some(0),
                resets: [None; 2],
            }),
            1.,
        );
        let label = e.label(&account).unwrap();
        assert_eq!(
            label
                .periods
                .as_ref()
                .unwrap()
                .each_ref()
                .map(QuotaPeriod::summary),
            ["5h —", "7d 0%"]
        );
        assert!(label.help().contains("未提供该周期额度"));
    }

    #[test]
    fn late_result_and_failed_refresh_stay_with_their_accounts() {
        let default = QuotaAccount::Codex(CodexHome::Default);
        let named = QuotaAccount::Codex(CodexHome::Custom("account-b".into()));
        let mut refresh = QuotaRefresh::default();
        let now = 10.0;
        let mut old = Entry::default();
        old.finish(
            Some(Quota {
                short: Some((FIVE_HOURS, 10)),
                week: Some(12),
                resets: [None; 2],
            }),
            now,
        );
        old.finish(None, now);
        refresh.entries.insert(default.clone(), old);
        refresh.entries.insert(named.clone(), Entry::default());
        refresh.active = Some((2, named.clone()));
        assert!(refresh.label(2, &named).is_none());
        assert!(refresh.label(2, &default).is_none());
        assert!(refresh.label(1, &default).is_none());

        refresh.active = Some((3, default.clone()));
        let label = refresh.label(3, &default).unwrap();
        assert_eq!(
            label
                .periods
                .as_ref()
                .unwrap()
                .each_ref()
                .map(QuotaPeriod::summary),
            ["5h 10%", "7d 12%"]
        );
        assert!(label.help().contains("刷新失败"));
        assert_eq!(
            refresh.entries[&default].next_refresh,
            Some(now + REFRESH_INTERVAL_SECS)
        );
    }
}
