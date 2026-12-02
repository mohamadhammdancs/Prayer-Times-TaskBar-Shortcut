//! Offline city list (GeoNames cities15000, CC BY 4.0) embedded in the binary.

use std::sync::OnceLock;

static DATA: &str = include_str!("../res/cities.tsv");

pub struct City {
    pub name: &'static str,
    ascii_name: &'static str,
    pub country: &'static str,
    pub lat: f64,
    pub lon: f64,
    pub population: u32,
    /// Arabic name from GeoNames, or "" when it has none.
    pub name_ar: &'static str,
}

/// All cities, sorted by population descending. Parsed once.
pub fn all() -> &'static [City] {
    static CITIES: OnceLock<Vec<City>> = OnceLock::new();
    CITIES.get_or_init(|| DATA.lines().filter_map(parse_line).collect())
}

fn parse_line(line: &'static str) -> Option<City> {
    let mut f = line.split('\t');
    Some(City {
        name: f.next()?,
        ascii_name: f.next()?,
        country: f.next()?,
        lat: f.next()?.parse().ok()?,
        lon: f.next()?.parse().ok()?,
        population: f.next()?.trim().parse().ok()?,
        name_ar: f.next().unwrap_or("").trim(),
    })
}

/// English spellings of the holy cities that the list names differently: (typed, name, country).
const ALIASES: [(&str, &str, &str); 3] = [("mecca", "Makkah", "SA"), ("medina", "Madinah", "SA"), ("madina", "Madinah", "SA")];

/// Folds text for matching: lower case and, for Arabic, without diacritics (harakat, shadda,
/// superscript alef) or tatweel, with the alef forms as plain alef, alef maqsura as yeh and teh
/// marbuta as heh, so "عمان" finds "عمّان".
fn fold(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(c, '\u{064B}'..='\u{065F}' | '\u{0670}' | '\u{0640}'))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
            'ى' => 'ي',
            'ة' => 'ه',
            c => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// Case-insensitive search on the name, the ASCII name or the Arabic name. Prefix matches come
/// first, then substring matches; each group is ordered by population (descending).
/// A query starting an alias ("mec", "medina") puts its city first.
pub fn search(query: &str, limit: usize) -> Vec<&'static City> {
    let q = fold(query.trim());
    if q.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut prefix: Vec<&'static City> = Vec::new();
    if q.len() >= 3 {
        for (alias, name, country) in ALIASES {
            if alias.starts_with(&q)
                && let Some(c) = all().iter().find(|c| c.name == name && c.country == country)
                && !prefix.iter().any(|p| std::ptr::eq(*p, c))
            {
                prefix.push(c);
            }
        }
    }
    let aliased = prefix.len();
    let mut substring = Vec::new();
    for c in all() {
        let (n, a, ar) = (c.name.to_lowercase(), c.ascii_name.to_lowercase(), fold(c.name_ar));
        if prefix[..aliased].iter().any(|p| std::ptr::eq(*p, c)) {
            continue;
        } else if n.starts_with(&q) || a.starts_with(&q) || ar.starts_with(&q) {
            prefix.push(c);
        } else if n.contains(&q) || a.contains(&q) || ar.contains(&q) {
            substring.push(c);
        }
    }
    prefix.extend(substring);
    prefix.truncate(limit);
    prefix
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_amman() {
        let r = search("amman", 5);
        assert_eq!(r[0].name, "Amman");
        assert_eq!(r[0].country, "JO");
    }
    #[test]
    fn search_prefix_before_substring() {
        let r = search("dub", 10);
        assert!(r.iter().any(|c| c.name == "Dubai" && c.country == "AE"));
        let is_prefix = |c: &&City| c.name.to_lowercase().starts_with("dub");
        let last_prefix = r.iter().rposition(is_prefix);
        let first_sub = r.iter().position(|c| !is_prefix(&c));
        if let (Some(l), Some(f)) = (last_prefix, first_sub) {
            assert!(l < f, "prefix matches must precede substring matches");
        }
    }
    #[test]
    fn search_aliases_come_first() {
        for (q, name) in [("mecca", "Makkah"), ("Mecca", "Makkah"), ("medina", "Madinah"), ("madina", "Madinah")] {
            let r = search(q, 20);
            assert_eq!((r[0].name, r[0].country), (name, "SA"), "{q}");
            assert_eq!(r.iter().filter(|c| c.name == name && c.country == "SA").count(), 1, "{q}: listed once");
        }
    }
    #[test]
    fn search_arabic_names() {
        let r = search("عمان", 5);
        assert_eq!((r[0].name, r[0].country), ("Amman", "JO"));
        let r = search("دبي", 5);
        assert_eq!((r[0].name, r[0].country), ("Dubai", "AE"));
        assert_eq!(search("القاهرة", 1)[0].country, "EG");
        assert_eq!(search("  مكة", 1)[0].name, "Makkah");
    }
    #[test]
    fn every_city_parses() {
        assert_eq!(all().len(), DATA.lines().count());
        assert!(all().iter().any(|c| c.name == "Amman" && c.name_ar == "عمّان"));
    }
    #[test]
    fn search_empty() { assert!(search("", 5).is_empty()); }
    #[test]
    fn search_case_insensitive() { assert_eq!(search("CAIRO", 1)[0].country, "EG"); }
}
