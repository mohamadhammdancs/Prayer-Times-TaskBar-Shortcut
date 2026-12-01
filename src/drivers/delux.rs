//! Delux M800 Pro and the original Ninjutso Sora (the same platform) on the receiver 248A:5B2F or
//! the cable 248A:5B2E (#323). The two are told apart by the receiver's product string.
//!
//! Protocol as documented by the original C++ PrayerBar (GPL-3.0, src/drivers/misc_mice.cpp,
//! PollDeluxM800); implemented here from those facts. Feature report 0C on FF00:0001, only the status
//! query is sent:
//!
//!   request  0C 01 20 00 NN ...        NN = sequence number, which the dongle wants to see rise
//!   reply    0C .. 20 .. .. .. [6] linked .. [18] level % [19] state (0 battery, 1 charging, 2 full)
//!
//! Not confirmed on hardware here.
use std::sync::atomic::{AtomicU8, Ordering};

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::{self, HidColl, HidDev};
use crate::util::sleep_ms;

const VID: u16 = 0x248A;
const CABLE: u16 = 0x5B2E;
const RECEIVER: u16 = 0x5B2F;
const REPORT: u8 = 0x0C;

static SEQUENCE: AtomicU8 = AtomicU8::new(0);

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub linked: bool,
    pub percent: Option<i32>,
    pub charging: bool,
}

/// A feature reply (report id included).
pub fn parse(r: &[u8]) -> Option<Reading> {
    if r.len() < 20 || r[0] != REPORT || r[2] != 0x20 || r[18] > 100 || r[19] > 2 {
        return None;
    }
    let linked = r[6] != 0 || r[18] > 0;
    let percent = match r[19] {
        2 => Some(100),
        _ => (linked && r[18] > 0).then_some(i32::from(r[18])),
    };
    Some(Reading { linked, percent, charging: r[19] != 0 })
}

fn ask(d: &HidDev) -> Option<Reading> {
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if !d.set_feature(&[REPORT, 0x01, 0x20, 0x00, seq]) {
        return None;
    }
    sleep_ms(20);
    d.get_feature(REPORT).and_then(|r| parse(&r))
}

fn query(c: &HidColl, receiver: bool) -> Option<Reading> {
    let d = HidDev::open_feature_only(c)?;
    let first = ask(&d)?;
    // A receiver that says "not linked" is asked once more, as the original does.
    if receiver && !first.linked {
        return ask(&d).or(Some(first));
    }
    Some(first)
}

pub fn poll(ctx: &mut PollContext) {
    for pid in [CABLE, RECEIVER] {
        if ctx.is_claimed(VID, pid) {
            continue;
        }
        if ctx.out.iter().any(|o| o.key == "delux:m800") {
            ctx.claim(VID, pid);
            continue;
        }
        let colls = ctx.find(VID, pid, |c| c.page() == 0xFF00 && c.usage() == 0x0001 && c.feat_len() >= 33);
        let receiver = pid == RECEIVER;
        let Some((c, reading)) = colls.iter().find_map(|c| query(c, receiver).map(|r| (c, r))) else { continue };
        // A cable that reports nothing linked leaves the receiver to answer.
        if !receiver && !reading.linked {
            continue;
        }
        let sora = hid::product_string(c).to_lowercase().contains("sora");
        let s = DeviceStatus {
            key: "delux:m800".into(),
            name: if sora { "Ninjutso Sora" } else { "Delux M800 Pro" }.into(),
            kind: DeviceKind::Mouse,
            via: if receiver { "2.4 GHz receiver" } else { "USB cable" }.into(),
            hw: Some((VID, pid)),
            grace_sec: 1800,
            percent: reading.percent.unwrap_or(-1),
            charging: reading.charging,
            connected: reading.linked,
            ..Default::default()
        };
        ctx.add(s, VID, pid);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(linked: u8, level: u8, state: u8) -> [u8; 33] {
        let mut r = [0u8; 33];
        r[0] = REPORT;
        r[2] = 0x20;
        r[6] = linked;
        r[18] = level;
        r[19] = state;
        r
    }

    #[test]
    fn replies() {
        assert_eq!(parse(&reply(1, 64, 0)), Some(Reading { linked: true, percent: Some(64), charging: false }));
        assert_eq!(parse(&reply(1, 30, 1)), Some(Reading { linked: true, percent: Some(30), charging: true }));
        assert_eq!(parse(&reply(1, 0, 2)), Some(Reading { linked: true, percent: Some(100), charging: true }));
        assert_eq!(parse(&reply(0, 0, 0)), Some(Reading { linked: false, percent: None, charging: false }));
        assert_eq!(parse(&reply(1, 101, 0)), None);
        assert_eq!(parse(&reply(1, 50, 3)), None);
        assert_eq!(parse(&[0x0C, 0, 0x21]), None);
    }
}
