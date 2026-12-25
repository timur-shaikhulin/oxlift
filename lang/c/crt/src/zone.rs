//! Local time as glibc computes it: a zone file (TZif: tzfile(5)) or a rule
//! as TZ holds it (`CET-1CEST,M3.5.0,M10.5.0/3`: tzset(3)), and a time's
//! fields in it. Only bytes and numbers: `posix` finds the files.
//!
//! Where a file or a rule is not as its description wants it, this does what
//! glibc does, so that a program gets the time it had in C: the part of a
//! rule that can be read holds (a blank after it is no error), a file is not
//! refused for the rule at its end, and its leap seconds count. glibc's own
//! reading of a rule is `sscanf`'s, and so is this one's.

const DAY: i64 = 86_400;

/// What holds at a time: the offset from UTC in seconds, whether it is
/// summer time, and the zone's name then.
#[derive(Debug, PartialEq, Eq)]
pub struct Local<'a> {
    pub offset: i64,
    pub summer: bool,
    pub name: &'a [u8],
    /// the leap seconds up to that time, to be taken off
    leap: i64,
    /// at a leap second itself: 1 (its clock shows :60)
    extra: i32,
}

/// The date a rule names for a change of the clock.
#[derive(Clone, Copy, Debug)]
enum Date {
    /// a day of the year from 0, February 29 counted
    Day(u16),
    /// a day of the year from 1, February 29 never counted (`J60` is March 1)
    Julian(u16),
    /// month, week (5: the last) and day of the week, Sunday 0 (`M3.5.0`)
    Month(u16, u16, u16),
}
/// One of a rule's two halves: the standard time and when summer time
/// starts, or summer time and when it ends.
#[derive(Clone, Debug)]
struct Half {
    name: Vec<u8>,
    offset: i64,
    date: Date,
    /// the time of that day, in seconds
    secs: i64,
}
/// A rule of TZ.
#[derive(Clone, Debug)]
pub struct Rule([Half; 2]);

#[derive(Clone, Debug)]
struct Type {
    offset: i64,
    summer: bool,
    name: Vec<u8>,
    /// the change to it was given in standard time, or in UTC
    standard: bool,
    universal: bool,
}
/// A zone file.
#[derive(Clone, Debug)]
pub struct File {
    types: Vec<Type>,
    /// from when, which type
    changes: Vec<(i64, u8)>,
    /// from when, how many seconds in all
    leaps: Vec<(i64, i64)>,
    /// for the times after the last change
    rule: Option<Rule>,
}

/// A time zone.
#[derive(Clone, Debug)]
pub enum Zone {
    File(File),
    Rule(Rule),
}

/// The text of a rule, read from its start.
struct Text<'a>(&'a [u8]);

impl<'a> Text<'a> {
    fn peek(&self) -> Option<u8> {
        self.0.first().copied()
    }
    fn skip(&mut self, c: u8) -> bool {
        let is = self.peek() == Some(c);
        if is {
            self.0 = &self.0[1..];
        }
        is
    }
    fn span(&mut self, of: impl Fn(u8) -> bool) -> &'a [u8] {
        let n = self.0.iter().position(|&c| !of(c)).unwrap_or(self.0.len());
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        a
    }
    /// sscanf's `%hu`: blanks, a sign and digits, the low 16 bits of the
    /// number. Without digits nothing is read.
    fn number(&mut self) -> Option<u16> {
        let mut t = Text(self.0);
        t.span(|c| matches!(c, b' ' | 9..=13));
        let minus = t.peek() == Some(b'-');
        if minus || t.peek() == Some(b'+') {
            t.0 = &t.0[1..];
        }
        let digits = t.span(|c| c.is_ascii_digit());
        if digits.is_empty() {
            return None;
        }
        self.0 = t.0;
        let n = digits.iter().try_fold(0u64, |n, d| n.checked_mul(10)?.checked_add((d - b'0') as u64));
        Some(match n {
            Some(n) if minus => n.wrapping_neg() as u16,
            Some(n) => n as u16,
            None => u16::MAX,
        })
    }
    /// Hours, minutes and seconds as far as they are there: the numbers read
    /// (`5:` is 5, and the colon is left).
    fn time(&mut self) -> Vec<u16> {
        let mut v = Vec::new();
        while v.len() < 3 {
            let mut t = Text(self.0);
            if !v.is_empty() && !t.skip(b':') {
                break;
            }
            let Some(n) = t.number() else { break };
            v.push(n);
            self.0 = t.0;
        }
        v
    }
    /// A zone's name: three letters or more, or what is between `<` and `>`.
    fn name(&mut self) -> Option<Vec<u8>> {
        let mut t = Text(self.0);
        let mut name = t.span(|c| c.is_ascii_alphabetic());
        if name.len() < 3 {
            t = Text(self.0);
            if !t.skip(b'<') {
                return None;
            }
            name = t.span(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'-');
            if !t.skip(b'>') || name.len() < 3 {
                return None;
            }
        }
        self.0 = t.0;
        Some(name.to_vec())
    }
    /// An offset, which TZ counts to the west. None: no number (a sign is read).
    fn offset(&mut self) -> Option<i64> {
        let east = self.peek() == Some(b'-');
        if east || self.peek() == Some(b'+') {
            self.0 = &self.0[1..];
        }
        let t = self.time();
        let part = |i: usize, most: u16| t.get(i).map_or(0, |&n| n.min(most) as i64);
        let secs = part(0, 24) * 3600 + part(1, 59) * 60 + part(2, 59);
        (!t.is_empty()).then_some(if east { secs } else { -secs })
    }
    /// When the clock changes, into `half`. False: the rest is not read, and
    /// what was read before the fault holds.
    fn change(&mut self, half: &mut Half, default: Date) -> bool {
        self.skip(b',');
        match self.peek() {
            Some(c) if c == b'J' || c.is_ascii_digit() => {
                let julian = self.skip(b'J');
                let digits = self.span(|c| c.is_ascii_digit());
                let n = digits.iter().fold(0u32, |n, d| n.saturating_mul(10).saturating_add((d - b'0') as u32));
                if julian {
                    half.date = Date::Julian(0);
                }
                if digits.is_empty() || n > 365 || julian && n == 0 {
                    return false;
                }
                half.date = if julian { Date::Julian(n as u16) } else { Date::Day(n as u16) };
            }
            Some(b'M') => {
                self.0 = &self.0[1..];
                let mut v = [0u16; 3];
                let mut n = 0;
                while n < 3 && (n == 0 || self.skip(b'.')) {
                    let Some(x) = self.number() else { break };
                    v[n] = x;
                    n += 1;
                }
                half.date = Date::Month(v[0], v[1], v[2]);
                if n < 3 || !(1..=12).contains(&v[0]) || !(1..=5).contains(&v[1]) || v[2] > 6 {
                    return false;
                }
            }
            None => half.date = default,
            _ => return false,
        }
        half.secs = match self.peek() {
            None | Some(b',') => 2 * 3600,
            Some(b'/') => {
                self.0 = &self.0[1..];
                if self.0.is_empty() {
                    return false;
                }
                let before = self.skip(b'-');
                let t = self.time();
                let part = |i: usize, or: i64| t.get(i).map_or(or, |&n| n as i64);
                let secs = part(0, 2) * 3600 + part(1, 0) * 60 + part(2, 0);
                if before { -secs } else { secs }
            }
            _ => return false,
        };
        true
    }
}

impl Rule {
    /// A value of TZ, and whether it names a summer time without its dates.
    /// It is never refused: what cannot be read is UTC.
    fn read(text: &[u8]) -> (Rule, bool) {
        let half = || Half { name: Vec::new(), offset: 0, date: Date::Day(0), secs: 0 };
        let mut r = Rule([half(), half()]);
        let mut t = Text(text);
        let undated = r.fill(&mut t);
        (r, undated)
    }
    fn fill(&mut self, t: &mut Text) -> bool {
        let [std, dst] = &mut self.0;
        let Some(name) = t.name() else { return false };
        std.name = name;
        if !t.peek().is_some_and(|c| c == b'+' || c == b'-' || c.is_ascii_digit()) {
            return false;
        }
        let Some(offset) = t.offset() else { return false };
        std.offset = offset;
        if t.0.is_empty() {
            (dst.name, dst.offset) = (std.name.clone(), std.offset);
            return false;
        }
        let mut undated = false;
        if let Some(name) = t.name() {
            dst.name = name;
            dst.offset = t.offset().unwrap_or(std.offset + 3600);
            undated = matches!(t.0, b"" | b",");
        }
        // (without dates: those of the United States)
        if t.change(std, Date::Month(3, 2, 0)) {
            t.change(dst, Date::Month(11, 1, 0));
        }
        undated
    }
    fn half(&self, summer: bool) -> Local<'_> {
        let h = &self.0[summer as usize];
        Local { offset: h.offset, summer, name: &h.name, leap: 0, extra: 0 }
    }
    fn at(&self, secs: i64) -> Local<'_> {
        // (the year is UTC's, as in glibc)
        let year = civil(secs.div_euclid(DAY)).0;
        let [start, end] = [0, 1].map(|i| self.0[i].change(year));
        // (south of the equator summer time ends first)
        self.half(if start > end { secs < end || secs >= start } else { secs >= start && secs < end })
    }
}

impl Half {
    /// When the clock changes in `year`.
    fn change(&self, year: i64) -> i64 {
        let first = days(year, 1);
        let leap = days(year + 1, 1) - first == 366;
        let day = match self.date {
            Date::Day(d) => d as i64,
            Date::Julian(d) => d as i64 - 1 + (d >= 60 && leap) as i64,
            Date::Month(m, week, day) => {
                // (a month that does not exist: the year's end, or its start)
                let m = m.min(13) as i64;
                let (start, end) = (days(year, m.max(1)), days(year, m + 1));
                let mut d = start + day as i64 - (start + 4).rem_euclid(7);
                if d < start {
                    d += 7;
                }
                for _ in 1..week {
                    if d + 7 >= end {
                        break;
                    }
                    d += 7;
                }
                d - first
            }
        };
        // (glibc: in a year before 1970 the clock changes in 1970)
        (first.max(0) + day).saturating_mul(DAY).saturating_add(self.secs - self.offset)
    }
}

/// The system's zone as Windows' registry has it, from what `reg query` says of
/// `TimeZoneInformation`: lines of a value's name, its type and what it is.
#[cfg(any(windows, test))]
pub struct Registry(pub String);

#[cfg(any(windows, test))]
impl Registry {
    pub fn value(&self, name: &str) -> Option<&str> {
        self.0.lines().find_map(|l| {
            let rest = l.trim_start().strip_prefix(name)?;
            let (_, value) = rest.strip_prefix(char::is_whitespace)?.trim_start().split_once(char::is_whitespace)?;
            Some(value.trim()).filter(|v| !v.is_empty())
        })
    }
    fn number(&self, name: &str) -> Option<i32> {
        u32::from_str_radix(self.value(name)?.strip_prefix("0x")?, 16).ok().map(|n| n as i32)
    }
    /// Whether the clock is to be changed for summer time, in a zone that has
    /// a name. (Without one Windows says no here, also where it is changed.)
    pub fn summer(&self) -> bool {
        self.number("DynamicDaylightTimeDisabled").unwrap_or(0) == 0
    }
    /// When a half of the year starts, as TZ has it (`M3.5.0/2:0:0`): eight
    /// numbers of 16 bits, the year (0: each), the month, which one of the
    /// weekdays in it, the time of the day (4), the weekday. `None`: no date.
    fn date(&self, name: &str) -> Option<String> {
        let hex = self.value(name).filter(|v| v.len() == 32 && v.is_ascii())?;
        let byte = |i: usize| u16::from_str_radix(&hex[i..i + 2], 16).ok();
        let mut n = [0; 8];
        for (i, n) in n.iter_mut().enumerate() {
            *n = byte(4 * i)? | byte(4 * i + 2)? << 8;
        }
        let [year, month, week, hour, minute, second, _, day] = n;
        (year == 0 && month != 0).then(|| format!("M{month}.{week}.{day}/{hour}:{minute}:{second}"))
    }
    /// The zone by its offsets and dates (`None`: it says none). The offsets
    /// are minutes to the west, as TZ counts them. Summer time that is switched
    /// off has no dates.
    pub fn zone(&self) -> Option<Zone> {
        let half = |name: &str| {
            let west = self.number("Bias")?.checked_add(self.number(name).unwrap_or(0))?;
            let (h, m) = (west.unsigned_abs() / 60, west.unsigned_abs() % 60);
            let [east, west] = if west > 0 { ['-', '+'] } else { ['+', '-'] };
            Some(format!("<{east}{h:02}{m:02}>{west}{h}:{m}"))
        };
        let mut rule = half("StandardBias")?;
        if let (Some(start), Some(end)) = (self.date("DaylightStart"), self.date("StandardStart")) {
            rule = format!("{rule}{},{start},{end}", half("DaylightBias")?);
        }
        Some(Zone::rule(rule.as_bytes(), || None))
    }
}

/// The zone file for a name Windows has for a zone.
#[cfg(windows)]
pub fn of_windows(name: &str) -> Option<&'static str> {
    WINDOWS.iter().find(|(w, _)| w.eq_ignore_ascii_case(name)).map(|(_, file)| *file)
}

/// Windows' names of the zones and the zone files for them: Unicode CLDR 48,
/// windowsZones.xml, the territory 001 (Copyright 1991-2025 Unicode, Inc.,
/// https://www.unicode.org/license.txt).
#[cfg(windows)]
#[rustfmt::skip]
const WINDOWS: [(&str, &str); 139] = [
    ("AUS Central Standard Time", "Australia/Darwin"),
    ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("Afghanistan Standard Time", "Asia/Kabul"),
    ("Alaskan Standard Time", "America/Anchorage"),
    ("Aleutian Standard Time", "America/Adak"),
    ("Altai Standard Time", "Asia/Barnaul"),
    ("Arab Standard Time", "Asia/Riyadh"),
    ("Arabian Standard Time", "Asia/Dubai"),
    ("Arabic Standard Time", "Asia/Baghdad"),
    ("Argentina Standard Time", "America/Buenos_Aires"),
    ("Astrakhan Standard Time", "Europe/Astrakhan"),
    ("Atlantic Standard Time", "America/Halifax"),
    ("Aus Central W. Standard Time", "Australia/Eucla"),
    ("Azerbaijan Standard Time", "Asia/Baku"),
    ("Azores Standard Time", "Atlantic/Azores"),
    ("Bahia Standard Time", "America/Bahia"),
    ("Bangladesh Standard Time", "Asia/Dhaka"),
    ("Belarus Standard Time", "Europe/Minsk"),
    ("Bougainville Standard Time", "Pacific/Bougainville"),
    ("Canada Central Standard Time", "America/Regina"),
    ("Cape Verde Standard Time", "Atlantic/Cape_Verde"),
    ("Caucasus Standard Time", "Asia/Yerevan"),
    ("Cen. Australia Standard Time", "Australia/Adelaide"),
    ("Central America Standard Time", "America/Guatemala"),
    ("Central Asia Standard Time", "Asia/Bishkek"),
    ("Central Brazilian Standard Time", "America/Cuiaba"),
    ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"),
    ("Central Pacific Standard Time", "Pacific/Guadalcanal"),
    ("Central Standard Time", "America/Chicago"),
    ("Central Standard Time (Mexico)", "America/Mexico_City"),
    ("Chatham Islands Standard Time", "Pacific/Chatham"),
    ("China Standard Time", "Asia/Shanghai"),
    ("Cuba Standard Time", "America/Havana"),
    ("Dateline Standard Time", "Etc/GMT+12"),
    ("E. Africa Standard Time", "Africa/Nairobi"),
    ("E. Australia Standard Time", "Australia/Brisbane"),
    ("E. Europe Standard Time", "Europe/Chisinau"),
    ("E. South America Standard Time", "America/Sao_Paulo"),
    ("Easter Island Standard Time", "Pacific/Easter"),
    ("Eastern Standard Time", "America/New_York"),
    ("Eastern Standard Time (Mexico)", "America/Cancun"),
    ("Egypt Standard Time", "Africa/Cairo"),
    ("Ekaterinburg Standard Time", "Asia/Yekaterinburg"),
    ("FLE Standard Time", "Europe/Kiev"),
    ("Fiji Standard Time", "Pacific/Fiji"),
    ("GMT Standard Time", "Europe/London"),
    ("GTB Standard Time", "Europe/Bucharest"),
    ("Georgian Standard Time", "Asia/Tbilisi"),
    ("Greenland Standard Time", "America/Godthab"),
    ("Greenwich Standard Time", "Atlantic/Reykjavik"),
    ("Haiti Standard Time", "America/Port-au-Prince"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"),
    ("India Standard Time", "Asia/Calcutta"),
    ("Iran Standard Time", "Asia/Tehran"),
    ("Israel Standard Time", "Asia/Jerusalem"),
    ("Jordan Standard Time", "Asia/Amman"),
    ("Kaliningrad Standard Time", "Europe/Kaliningrad"),
    ("Korea Standard Time", "Asia/Seoul"),
    ("Libya Standard Time", "Africa/Tripoli"),
    ("Line Islands Standard Time", "Pacific/Kiritimati"),
    ("Lord Howe Standard Time", "Australia/Lord_Howe"),
    ("Magadan Standard Time", "Asia/Magadan"),
    ("Magallanes Standard Time", "America/Punta_Arenas"),
    ("Marquesas Standard Time", "Pacific/Marquesas"),
    ("Mauritius Standard Time", "Indian/Mauritius"),
    ("Middle East Standard Time", "Asia/Beirut"),
    ("Montevideo Standard Time", "America/Montevideo"),
    ("Morocco Standard Time", "Africa/Casablanca"),
    ("Mountain Standard Time", "America/Denver"),
    ("Mountain Standard Time (Mexico)", "America/Mazatlan"),
    ("Myanmar Standard Time", "Asia/Rangoon"),
    ("N. Central Asia Standard Time", "Asia/Novosibirsk"),
    ("Namibia Standard Time", "Africa/Windhoek"),
    ("Nepal Standard Time", "Asia/Katmandu"),
    ("New Zealand Standard Time", "Pacific/Auckland"),
    ("Newfoundland Standard Time", "America/St_Johns"),
    ("Norfolk Standard Time", "Pacific/Norfolk"),
    ("North Asia East Standard Time", "Asia/Irkutsk"),
    ("North Asia Standard Time", "Asia/Krasnoyarsk"),
    ("North Korea Standard Time", "Asia/Pyongyang"),
    ("Omsk Standard Time", "Asia/Omsk"),
    ("Pacific SA Standard Time", "America/Santiago"),
    ("Pacific Standard Time", "America/Los_Angeles"),
    ("Pacific Standard Time (Mexico)", "America/Tijuana"),
    ("Pakistan Standard Time", "Asia/Karachi"),
    ("Paraguay Standard Time", "America/Asuncion"),
    ("Qyzylorda Standard Time", "Asia/Qyzylorda"),
    ("Romance Standard Time", "Europe/Paris"),
    ("Russia Time Zone 10", "Asia/Srednekolymsk"),
    ("Russia Time Zone 11", "Asia/Kamchatka"),
    ("Russia Time Zone 3", "Europe/Samara"),
    ("Russian Standard Time", "Europe/Moscow"),
    ("SA Eastern Standard Time", "America/Cayenne"),
    ("SA Pacific Standard Time", "America/Bogota"),
    ("SA Western Standard Time", "America/La_Paz"),
    ("SE Asia Standard Time", "Asia/Bangkok"),
    ("Saint Pierre Standard Time", "America/Miquelon"),
    ("Sakhalin Standard Time", "Asia/Sakhalin"),
    ("Samoa Standard Time", "Pacific/Apia"),
    ("Sao Tome Standard Time", "Africa/Sao_Tome"),
    ("Saratov Standard Time", "Europe/Saratov"),
    ("Singapore Standard Time", "Asia/Singapore"),
    ("South Africa Standard Time", "Africa/Johannesburg"),
    ("South Sudan Standard Time", "Africa/Juba"),
    ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Sudan Standard Time", "Africa/Khartoum"),
    ("Syria Standard Time", "Asia/Damascus"),
    ("Taipei Standard Time", "Asia/Taipei"),
    ("Tasmania Standard Time", "Australia/Hobart"),
    ("Tocantins Standard Time", "America/Araguaina"),
    ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Tomsk Standard Time", "Asia/Tomsk"),
    ("Tonga Standard Time", "Pacific/Tongatapu"),
    ("Transbaikal Standard Time", "Asia/Chita"),
    ("Turkey Standard Time", "Europe/Istanbul"),
    ("Turks And Caicos Standard Time", "America/Grand_Turk"),
    ("US Eastern Standard Time", "America/Indianapolis"),
    ("US Mountain Standard Time", "America/Phoenix"),
    ("UTC", "Etc/UTC"),
    ("UTC+12", "Etc/GMT-12"),
    ("UTC+13", "Etc/GMT-13"),
    ("UTC-02", "Etc/GMT+2"),
    ("UTC-08", "Etc/GMT+8"),
    ("UTC-09", "Etc/GMT+9"),
    ("UTC-11", "Etc/GMT+11"),
    ("Ulaanbaatar Standard Time", "Asia/Ulaanbaatar"),
    ("Venezuela Standard Time", "America/Caracas"),
    ("Vladivostok Standard Time", "Asia/Vladivostok"),
    ("Volgograd Standard Time", "Europe/Volgograd"),
    ("W. Australia Standard Time", "Australia/Perth"),
    ("W. Central Africa Standard Time", "Africa/Lagos"),
    ("W. Europe Standard Time", "Europe/Berlin"),
    ("W. Mongolia Standard Time", "Asia/Hovd"),
    ("West Asia Standard Time", "Asia/Tashkent"),
    ("West Bank Standard Time", "Asia/Hebron"),
    ("West Pacific Standard Time", "Pacific/Port_Moresby"),
    ("Yakutsk Standard Time", "Asia/Yakutsk"),
    ("Yukon Standard Time", "America/Whitehorse"),
];

impl File {
    /// The zone with the standard time it has last all year.
    #[cfg(windows)]
    pub fn without_summer(self) -> Zone {
        let std = match &self.rule {
            Some(Rule([std, _])) => Some((std.offset, std.name.clone())),
            None => {
                let last = self.changes.iter().rev().map(|c| &self.types[c.1 as usize]);
                last.chain(&self.types).find(|t| !t.summer).map(|t| (t.offset, t.name.clone()))
            }
        };
        let Zone::Rule(mut rule) = Zone::utc() else { unreachable!() };
        if let Some((offset, name)) = std {
            for half in &mut rule.0 {
                (half.offset, half.name) = (offset, name.clone());
            }
        }
        Zone::Rule(rule)
    }
    /// A zone file's bytes. None: it is none, or it is cut or spoilt.
    pub fn read(data: &[u8]) -> Option<File> {
        let (head, rest) = Head::read(data)?;
        if head.version == 0 {
            return head.body(rest, 4).map(|(f, _)| f);
        }
        // (the same again with times of 64 bits, then the rule in a line)
        let (head, rest) = Head::read(rest.get(head.size(4)?..)?)?;
        let (mut file, line) = head.body(rest, 8)?;
        // (glibc takes the last byte for the line's end, whatever it is, and
        // no file without a line)
        if line.len() < 2 {
            return None;
        }
        if let [b'\n', rule @ .., _] = line {
            let rule = rule.split(|&c| c == 0).next().unwrap_or(rule);
            file.rule = (!rule.is_empty()).then(|| Rule::read(rule).0);
        }
        Some(file)
    }
    /// The type that holds at a time; None: the rule does.
    fn of(&self, secs: i64) -> Option<&Type> {
        match self.changes.partition_point(|c| c.0 <= secs) {
            0 => self.types.iter().find(|t| !t.summer).or(self.types.first()),
            n if n == self.changes.len() && self.rule.is_some() => None,
            n => self.types.get(self.changes[n - 1].1 as usize),
        }
    }
    fn at(&self, secs: i64) -> Local<'_> {
        let mut l = match (self.of(secs), &self.rule) {
            (Some(t), _) => Local { offset: t.offset, summer: t.summer, name: &t.name, leap: 0, extra: 0 },
            (None, Some(r)) => r.at(secs),
            (None, None) => Local { offset: 0, summer: false, name: b"UTC", leap: 0, extra: 0 },
        };
        if let Some(n) = self.leaps.iter().rposition(|l| l.0 <= secs) {
            let (from, sum) = self.leaps[n];
            let before = if n > 0 { self.leaps[n - 1].1 } else { 0 };
            l.leap = sum;
            l.extra = (from == secs && sum > before) as i32;
        }
        l
    }
}

/// The start of a zone file's two parts: how many of each there are.
struct Head {
    version: u8,
    universal: usize,
    standard: usize,
    leaps: usize,
    changes: usize,
    types: usize,
    names: usize,
}
impl Head {
    fn read(data: &[u8]) -> Option<(Head, &[u8])> {
        let (head, rest) = data.split_at_checked(44)?;
        if !head.starts_with(b"TZif") {
            return None;
        }
        let n = |i: usize| Some(u32::from_be_bytes(head[20 + 4 * i..24 + 4 * i].try_into().ok()?) as usize);
        let h = Head { version: head[4], universal: n(0)?, standard: n(1)?, leaps: n(2)?, changes: n(3)?, types: n(4)?, names: n(5)? };
        Some((h, rest))
    }
    /// The bytes after this start, with times of `width` bytes.
    fn size(&self, width: usize) -> Option<usize> {
        [(self.changes, width + 1), (self.types, 6), (self.names, 1), (self.leaps, width + 4), (self.standard, 1), (self.universal, 1)]
            .iter()
            .try_fold(0usize, |sum, &(n, size)| sum.checked_add(n.checked_mul(size)?))
    }
    /// The part, and what follows it.
    fn body<'a>(&self, data: &'a [u8], width: usize) -> Option<(File, &'a [u8])> {
        let (mut data, rest) = data.split_at_checked(self.size(width)?)?;
        let mut take = |n: usize| {
            let (a, b) = data.split_at(n);
            data = b;
            a
        };
        let number = |b: &[u8]| b.iter().fold(if b[0] < 128 { 0i64 } else { -1 }, |n, &c| n << 8 | c as i64);
        let is = |marks: &[u8], i: usize| marks.get(i).is_some_and(|&m| m != 0);
        let times = take(self.changes * width);
        let which = take(self.changes);
        let types = take(self.types * 6);
        let names = take(self.names);
        let leaps = take(self.leaps * (width + 4));
        let [standard, universal] = [self.standard, self.universal].map(take);
        let types: Vec<Type> = types
            .chunks_exact(6)
            .enumerate()
            .map(|(i, t)| {
                let name = names.get(t[5] as usize..)?;
                let name = name.split(|&c| c == 0).next()?.to_vec();
                (t[4] <= 1).then(|| Type { offset: number(&t[..4]), summer: t[4] == 1, name, standard: is(standard, i), universal: is(universal, i) })
            })
            .collect::<Option<_>>()?;
        if types.is_empty() || which.iter().any(|&t| t as usize >= types.len()) {
            return None;
        }
        let changes = times.chunks_exact(width).map(number).zip(which.iter().copied()).collect();
        let leaps = leaps.chunks_exact(width + 4).map(|l| (number(&l[..width]), number(&l[width..]))).collect();
        Some((File { types, changes, leaps, rule: None }, rest))
    }
}

impl Zone {
    pub fn utc() -> Zone {
        Zone::Rule(Rule::read(b"UTC0").0)
    }
    /// A rule; `posixrules` gives the file with the dates of a summer time
    /// that has none, if there is one.
    pub fn rule(text: &[u8], posixrules: impl FnOnce() -> Option<File>) -> Zone {
        let (mut rule, undated) = Rule::read(text);
        let Some(file) = undated.then(posixrules).flatten().filter(|f| f.types.len() > 1) else {
            return Zone::Rule(rule);
        };
        // (glibc's own sums, not the same hour of the day as there)
        let to = file.changes.iter().map(|c| &file.types[c.1 as usize]);
        let std = to.chain(&file.types).find(|t| !t.summer).map_or(0, |t| t.offset);
        let mut summer = false;
        let changes = file.changes.iter().map(|&(at, to)| {
            let to = &file.types[to as usize];
            let later = match to {
                Type { universal: true, .. } => 0,
                Type { standard: false, .. } if summer => rule.0[1].offset,
                _ => rule.0[0].offset - std,
            };
            summer = to.summer;
            (at.saturating_add(later), summer as u8)
        });
        let changes = changes.collect();
        let types = [false, true].map(|summer| {
            let h = &rule.0[summer as usize];
            Type { offset: h.offset, summer, name: h.name.clone(), standard: false, universal: false }
        });
        // After the file's last change its rule has the dates, if it has a
        // summer time: a file names only the changes before the rule's (`zic -b
        // slim`), so that may be all of today's (ox-sqlite issue 126). (glibc's
        // one fault not taken over: then it has the file's offsets and names too)
        let dates = file.rule.filter(|Rule([std, dst])| (std.offset, &std.name) != (dst.offset, &dst.name));
        let rule = dates.map(|dates| {
            for (half, of) in rule.0.iter_mut().zip(dates.0) {
                (half.date, half.secs) = (of.date, of.secs);
            }
            rule
        });
        Zone::File(File { types: types.into(), changes, leaps: file.leaps, rule })
    }
    pub fn at(&self, secs: i64) -> Local<'_> {
        match self {
            Zone::File(f) => f.at(secs),
            Zone::Rule(r) => r.at(secs),
        }
    }
}

impl Local<'_> {
    /// struct tm's first nine fields for the time `secs` at which this holds:
    /// second, minute, hour, day, month from 0, year from 1900, day of the
    /// week and of the year from 0, summer time. None: the year is no int.
    pub fn fields(&self, secs: i64) -> Option<[i32; 9]> {
        let t = secs.checked_add(self.offset)?.checked_sub(self.leap)?;
        let (day, s) = (t.div_euclid(DAY), t.rem_euclid(DAY) as i32);
        let (year, month, date) = civil(day);
        Some([
            s % 60 + self.extra,
            s / 60 % 60,
            s / 3600,
            date as i32,
            month as i32 - 1,
            i32::try_from(year - 1900).ok()?,
            (day + 4).rem_euclid(7) as i32,
            (day - days(year, 1)) as i32,
            self.summer as i32,
        ])
    }
}

/// The days from 1970-01-01 to the first of a month, from 1 (13: the next
/// year's first), in the calendar that runs in 400 years of 146,097 days.
fn days(year: i64, month: i64) -> i64 {
    // (years that start in March, so that February 29 is their last day)
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let of = y.rem_euclid(400);
    y.div_euclid(400) * 146_097 + of * 365 + of / 4 - of / 100 + (153 * m + 2) / 5 - 719_468
}
/// The year, month and day of the month of a day from 1970-01-01.
fn civil(day: i64) -> (i64, i64, i64) {
    let day = day + 719_468;
    let (era, d) = (day.div_euclid(146_097), day.rem_euclid(146_097));
    let of = (d - d / 1460 + d / 36_524 - d / 146_096) / 365;
    let d = d - (365 * of + of / 4 - of / 100);
    let m = (5 * d + 2) / 153;
    let date = d - (153 * m + 2) / 5 + 1;
    let y = era * 400 + of;
    if m < 10 { (y, m + 3, date) } else { (y + 1, m - 9, date) }
}
