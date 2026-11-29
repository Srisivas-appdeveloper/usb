//! The laptop advisor: which key opens the boot menu on which laptop.
//!
//! The list is `data/laptops.json`, bundled with the app and searched
//! offline. Every entry names the manufacturer's own pages it was taken
//! from; `data/laptops.sources.md` quotes them. An entry says nothing its
//! sources do not say, so fields may be missing.

use serde::Deserialize;

const BUNDLED: &str = include_str!("../../../../data/laptops.json");
const SCHEMA: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Laptop {
    pub id: String,
    pub maker: String,
    /// The product lines the entry covers, as its sources name them.
    pub lines: Vec<String>,
    /// How to get to the menu that starts the computer from a USB drive
    /// once.
    pub boot_menu: Option<String>,
    /// How to get into the firmware (BIOS or UEFI) settings.
    pub setup: Option<String>,
    pub secure_boot: Option<String>,
    /// What the maker says about the TPM that Windows 11 asks for.
    pub tpm: Option<String>,
    #[serde(default)]
    pub notes: Vec<String>,
    /// The maker's pages the entry was taken from.
    pub sources: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Advisor {
    pub schema: u32,
    /// The day the entries were last read against their sources.
    pub checked: String,
    pub entries: Vec<Laptop>,
}

impl Advisor {
    /// The list that ships with the app.
    pub fn bundled() -> Result<Self, String> {
        Self::parse(BUNDLED)
    }

    pub fn parse(json: &str) -> Result<Self, String> {
        let advisor: Advisor = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if advisor.schema != SCHEMA {
            return Err(format!("schema {} is not supported", advisor.schema));
        }
        for (index, laptop) in advisor.entries.iter().enumerate() {
            let problem = if laptop.id.is_empty() || laptop.maker.trim().is_empty() {
                Some("it needs an id and a maker")
            } else if advisor.entries[..index]
                .iter()
                .any(|earlier| earlier.id == laptop.id)
            {
                Some("its id is used twice")
            } else if laptop.boot_menu.is_none() && laptop.setup.is_none() {
                Some("it says neither how to reach the boot menu nor the settings")
            } else if laptop.sources.is_empty()
                || !laptop
                    .sources
                    .iter()
                    .all(|source| source.starts_with("https://"))
            {
                Some("it needs the https address of each of its sources")
            } else {
                None
            };
            if let Some(problem) = problem {
                return Err(format!("laptop entry {}: {problem}", laptop.id));
            }
        }
        Ok(advisor)
    }

    /// The entries that match `query`, best first. An empty query lists
    /// every entry. Words may be misspelt a little ("lenvo", "thinkpd");
    /// words that match nothing, such as model numbers, are ignored.
    pub fn search(&self, query: &str) -> Vec<&Laptop> {
        let wanted = words(query);
        if wanted.is_empty() {
            return self.entries.iter().collect();
        }
        let mut hits: Vec<(u32, usize, &Laptop)> = self
            .entries
            .iter()
            .enumerate()
            .filter_map(|(index, laptop)| {
                let maker = words(&laptop.maker);
                let lines: Vec<String> = laptop.lines.iter().flat_map(|line| words(line)).collect();
                let score: u32 = wanted
                    .iter()
                    .map(|word| {
                        // A product line says more than the maker's name.
                        let in_lines = lines.iter().map(|have| closeness(word, have)).max();
                        let in_maker = maker.iter().map(|have| closeness(word, have)).max();
                        (in_lines.unwrap_or(0) * 2).max(in_maker.unwrap_or(0))
                    })
                    .sum();
                (score > 0).then_some((score, index, laptop))
            })
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        hits.into_iter().map(|(_, _, laptop)| laptop).collect()
    }
}

/// The lowercase words of `text`: runs of letters and digits.
fn words(text: &str) -> Vec<String> {
    text.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// How well the typed word `typed` matches the word `have`: 3 for the same
/// word, 2 when `have` starts with it, 1 when they differ by a typing
/// slip, 0 otherwise.
fn closeness(typed: &str, have: &str) -> u32 {
    if typed == have {
        return 3;
    }
    if typed.chars().count() >= 2 && have.starts_with(typed) {
        return 2;
    }
    // One slip in a word of four letters or more, two in one of eight.
    let length = typed.chars().count();
    let allowed = match length {
        0..=3 => return 0,
        4..=7 => 1,
        _ => 2,
    };
    u32::from(slips(typed, have) <= allowed)
}

/// The number of single-letter changes (a letter added, left out or
/// replaced, or two neighbours swapped) that turn `a` into `b`.
fn slips(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut rows = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in rows.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in rows[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let replace = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (rows[i - 1][j] + 1)
                .min(rows[i][j - 1] + 1)
                .min(rows[i - 1][j - 1] + replace);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(rows[i - 2][j - 2] + 1);
            }
            rows[i][j] = best;
        }
    }
    rows[a.len()][b.len()]
}
