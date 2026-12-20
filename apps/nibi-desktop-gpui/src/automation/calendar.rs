//! 本地日历时间计算（不引入额外时间库）。
//!
//! 自动化调度规则全部使用本地时区（与旧桌面 `new Date(y, m, d, h, min)` /
//! `croner` 一致）。这里用平台 API 做 epoch 毫秒与本地区间字段的互转，并只做
//! 与平台无关的日期加法，供 cron 与 `scheduleRule` 计算复用。

use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    /// 0=周日 .. 6=周六（与 JS `Date.getDay()` 一致）。
    pub weekday: u32,
}

pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// 公历日期 → 距 1970-01-01 的天数（Howard Hinnant 算法）。
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = i64::from(year) - i64::from(month <= 2);
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let month = i64::from(month);
    let day = i64::from(day);
    let doy = (153 * (month + if month > 2 { -3 } else { 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// 距 1970-01-01 的天数 → 公历日期。
pub fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = year + i64::from(month <= 2);
    (year as i32, month as u32, day as u32)
}

pub fn weekday_from_days(days: i64) -> u32 {
    // 1970-01-01 是周四（4）。
    (days + 4).rem_euclid(7) as u32
}

pub fn weekday_for(year: i32, month: u32, day: u32) -> u32 {
    weekday_from_days(days_from_civil(year, month, day))
}

pub fn add_days(year: i32, month: u32, day: u32, delta: i64) -> (i32, u32, u32) {
    civil_from_days(days_from_civil(year, month, day) + delta)
}

/// 月份偏移（0-based month index 输入），返回规范化的 (year, month 1-12)。
pub fn add_months(year: i32, month: u32, delta: i64) -> (i32, u32) {
    let total = i64::from(year) * 12 + i64::from(month.saturating_sub(1)) + delta;
    let new_year = total.div_euclid(12);
    let new_month = total.rem_euclid(12) + 1;
    (new_year as i32, new_month as u32)
}

fn clamp_datetime(mut value: LocalDateTime) -> LocalDateTime {
    value.weekday = weekday_for(value.year, value.month, value.day);
    value
}

#[cfg(unix)]
fn system_local_parts(ms: i64) -> Option<LocalDateTime> {
    let seconds = ms.div_euclid(1000) as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: `tm` is valid writable memory; localtime_r does not retain the pointer.
    let result = unsafe { libc::localtime_r(&seconds, &mut tm) };
    if result.is_null() {
        return None;
    }
    Some(clamp_datetime(LocalDateTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
        weekday: 0,
    }))
}

#[cfg(unix)]
fn system_local_to_ms(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<i64> {
    if month == 0 || month > 12 || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = year - 1900;
    tm.tm_mon = (month - 1) as i32;
    tm.tm_mday = day as i32;
    tm.tm_hour = hour as i32;
    tm.tm_min = minute as i32;
    tm.tm_sec = second as i32;
    tm.tm_isdst = -1;
    // SAFETY: `tm` is a valid pointer for the duration of the call.
    let seconds = unsafe { libc::mktime(&mut tm) };
    (seconds != -1).then(|| seconds as i64 * 1000)
}

#[cfg(windows)]
mod windows_time {
    use super::{LocalDateTime, clamp_datetime, days_in_month};
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    unsafe extern "system" {
        fn SystemTimeToFileTime(local: *const SystemTime, file: *mut FileTime) -> i32;
        fn FileTimeToSystemTime(file: *const FileTime, local: *mut SystemTime) -> i32;
        fn SystemTimeToTzSpecificLocalTime(
            timezone: *const c_void,
            utc: *const SystemTime,
            local: *mut SystemTime,
        ) -> i32;
        fn TzSpecificLocalTimeToSystemTime(
            timezone: *const c_void,
            local: *const SystemTime,
            utc: *mut SystemTime,
        ) -> i32;
    }

    const EPOCH_TICKS: i64 = 116_444_736_000_000_000;
    const TICKS_PER_MS: i64 = 10_000;

    fn to_unix_ms(file: FileTime) -> Option<i64> {
        let ticks = (i64::from(file.high) << 32) | i64::from(file.low);
        Some((ticks - EPOCH_TICKS).div_euclid(TICKS_PER_MS))
    }

    fn to_file_time(ms: i64) -> Option<FileTime> {
        let ticks = ms.checked_mul(TICKS_PER_MS)?.checked_add(EPOCH_TICKS)?;
        if ticks < 0 {
            return None;
        }
        Some(FileTime {
            low: (ticks as u64 & 0xffff_ffff) as u32,
            high: ((ticks as u64) >> 32) as u32,
        })
    }

    pub(super) fn local_parts(ms: i64) -> Option<LocalDateTime> {
        let file = to_file_time(ms)?;
        let mut utc = SystemTime {
            year: 0,
            month: 0,
            day_of_week: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
            milliseconds: 0,
        };
        let mut local = utc;
        // SAFETY: pointers reference stack values valid for the call.
        let ok = unsafe {
            FileTimeToSystemTime(&file, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
        };
        // FileTimeToSystemTime returns non-zero on success.
        if ok {
            return None;
        }
        Some(clamp_datetime(LocalDateTime {
            year: i32::from(local.year),
            month: u32::from(local.month),
            day: u32::from(local.day),
            hour: u32::from(local.hour),
            minute: u32::from(local.minute),
            second: u32::from(local.second),
            weekday: 0,
        }))
    }

    pub(super) fn local_to_ms(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
    ) -> Option<i64> {
        if !(1..=12).contains(&month)
            || day == 0
            || day > days_in_month(year, month)
            || !(1601..=9999).contains(&year)
        {
            return None;
        }
        let local = SystemTime {
            year: year as u16,
            month: month as u16,
            day_of_week: 0,
            day: day as u16,
            hour: hour as u16,
            minute: minute as u16,
            second: second as u16,
            milliseconds: 0,
        };
        let mut utc = local;
        // SAFETY: pointers reference stack values valid for the call.
        let utc_ok =
            unsafe { TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) != 0 };
        let source = if utc_ok {
            utc
        } else {
            // DST 不存在的本地时刻（spring-forward gap）：按 UTC 解释会让时间提前/推迟，
            // 这里直接失败，由调用方跳过/回退到相邻候选。
            return None;
        };
        let mut file = FileTime { low: 0, high: 0 };
        // SAFETY: pointers reference stack values valid for the call.
        if unsafe { SystemTimeToFileTime(&source, &mut file) } == 0 {
            return None;
        }
        to_unix_ms(file)
    }
}

#[cfg(not(any(unix, windows)))]
fn system_local_parts(_ms: i64) -> Option<LocalDateTime> {
    None
}

#[cfg(not(any(unix, windows)))]
fn system_local_to_ms(
    _year: i32,
    _month: u32,
    _day: u32,
    _hour: u32,
    _minute: u32,
    _second: u32,
) -> Option<i64> {
    None
}

/// epoch 毫秒 → 本地日期时间。
pub fn local_date_time(ms: i64) -> Option<LocalDateTime> {
    #[cfg(unix)]
    {
        system_local_parts(ms)
    }
    #[cfg(windows)]
    {
        windows_time::local_parts(ms)
    }
    #[cfg(not(any(unix, windows)))]
    {
        system_local_parts(ms)
    }
}

/// 本地日期时间 → epoch 毫秒。无效日期/不存在的本地时刻返回 None。
pub fn local_to_epoch_ms(
    year: i32,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> Option<i64> {
    if !(0..=23).contains(&hour) || !(0..=59).contains(&minute) || !(0..=59).contains(&second) {
        return None;
    }
    if !(1..=12).contains(&month) || day == 0 || day > days_in_month(year, month) {
        return None;
    }
    #[cfg(unix)]
    {
        system_local_to_ms(year, month, day, hour, minute, second)
    }
    #[cfg(windows)]
    {
        windows_time::local_to_ms(year, month, day, hour, minute, second)
    }
    #[cfg(not(any(unix, windows)))]
    {
        system_local_to_ms(year, month, day, hour, minute, second)
    }
}

/// 当前本地时区偏移（分钟，东区为正）。用于 UI 展示 `GMT+8`。
pub fn local_offset_minutes(ms: i64) -> i32 {
    let Some(local) = local_date_time(ms) else {
        return 0;
    };
    let local_as_utc = days_from_civil(local.year, local.month, local.day) * 86_400_000
        + i64::from(local.hour) * 3_600_000
        + i64::from(local.minute) * 60_000
        + i64::from(local.second) * 1_000;
    let truncated_ms = ms.div_euclid(1000) * 1000;
    ((local_as_utc - truncated_ms) / 60_000) as i32
}

pub fn format_gmt_offset(offset_minutes: i32) -> String {
    if offset_minutes == 0 {
        return "GMT".to_owned();
    }
    let sign = if offset_minutes > 0 { '+' } else { '-' };
    let absolute = offset_minutes.abs();
    let hours = absolute / 60;
    let minutes = absolute % 60;
    if minutes == 0 {
        format!("GMT{sign}{hours}")
    } else {
        format!("GMT{sign}{hours}:{minutes:02}")
    }
}

/// 两个本地日期时间比较（仅日期字段）。
pub fn compare_date(left: (i32, u32, u32), right: (i32, u32, u32)) -> Ordering {
    left.cmp(&right)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_date_conversions_roundtrip() {
        for (y, m, d) in [
            (1970, 1, 1),
            (2000, 2, 29),
            (2024, 12, 31),
            (2026, 7, 16),
            (2126, 1, 1),
        ] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
        assert_eq!(weekday_for(1970, 1, 1), 4);
        assert_eq!(weekday_for(2024, 1, 1), 1);
        assert_eq!(add_days(2026, 8, 4, 40), (2026, 9, 13));
        assert_eq!(add_months(2026, 1, 1200), (2126, 1));
    }

    #[test]
    fn local_time_roundtrip_and_offset() {
        let ms = local_to_epoch_ms(2026, 7, 16, 17, 31, 0).expect("local time");
        let parts = local_date_time(ms).expect("parts");
        assert_eq!((parts.year, parts.month, parts.day), (2026, 7, 16));
        assert_eq!((parts.hour, parts.minute, parts.second), (17, 31, 0));
        assert_eq!(format_gmt_offset(0), "GMT");
        assert_eq!(format_gmt_offset(480), "GMT+8");
        assert_eq!(format_gmt_offset(-210), "GMT-3:30");
    }
}
