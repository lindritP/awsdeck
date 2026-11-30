//! Cost Explorer: costs per month, per service and per tag value. Every request costs 1 cent, so answers are kept on
//! disk for [`MAX_AGE`] and read again only on request.

use std::path::PathBuf;

use aws_sdk_costexplorer::{
    Client,
    types::{
        CostAllocationTagStatus, DateInterval, Expression, Granularity, GroupDefinition,
        GroupDefinitionType, TagValues,
    },
};
use jiff::{SignedDuration, Timestamp, ToSpan, civil::Date, tz::TimeZone};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{
    backend::BackendError,
    errors::Errors,
    resource::{Cell, Item, Kind, Page, Scope, SortValue, Tone},
};

type Result<T> = std::result::Result<T, BackendError>;

/// Cost Explorer updates its data a few times a day.
pub const MAX_AGE: SignedDuration = SignedDuration::from_hours(6);

const METRIC: &str = "UnblendedCost";
/// The longest bar, in characters.
const BAR: f64 = 32.0;

/// What Cost Explorer answered, as kept on disk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Costs {
    /// `USD`
    pub unit: String,
    /// The first day of each period, oldest first.
    pub periods: Vec<String>,
    /// A service, a tag value or the total, with one amount per period.
    pub rows: Vec<(String, Vec<f64>)>,
}

/// An active cost allocation tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagKey {
    pub key: String,
    /// `UserDefined` or `AWSGenerated`
    pub kind: String,
    pub last_used: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct Cached<T> {
    fetched: i64,
    data: T,
}

/// Answers of Cost Explorer on disk, one file each.
#[derive(Debug, Clone, Default)]
pub struct Cache {
    dir: Option<PathBuf>,
}

impl Cache {
    pub fn new(dir: Option<PathBuf>) -> Self {
        Self { dir }
    }

    fn path(&self, name: &str) -> Option<PathBuf> {
        let name: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        Some(self.dir.as_ref()?.join(format!("{name}.json")))
    }

    pub fn load<T: DeserializeOwned>(&self, name: &str, now: Timestamp) -> Option<T> {
        let text = std::fs::read_to_string(self.path(name)?).ok()?;
        let cached: Cached<T> = serde_json::from_str(&text).ok()?;
        let age = now.duration_since(Timestamp::from_second(cached.fetched).ok()?);
        (age >= SignedDuration::ZERO && age < MAX_AGE).then_some(cached.data)
    }

    /// Best effort: without the file, the next look costs another request.
    pub fn store<T: Serialize>(&self, name: &str, data: T, now: Timestamp) {
        let Some(path) = self.path(name) else {
            return;
        };
        let cached = Cached {
            fetched: now.as_second(),
            data,
        };
        if let Some(dir) = path.parent()
            && std::fs::create_dir_all(dir).is_ok()
            && let Ok(text) = serde_json::to_string(&cached)
        {
            let _ = std::fs::write(path, text);
        }
    }

    pub fn forget(&self, name: &str) {
        if let Some(path) = self.path(name) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Today in UTC, the time zone of Cost Explorer.
pub fn today(now: Timestamp) -> Date {
    now.to_zoned_datetime(TimeZone::UTC).date()
}

/// `2026-11` → the first of November 2026.
fn month_start(month: &str) -> Result<Date> {
    format!("{month}-01")
        .parse()
        .map_err(|_| BackendError::Other(format!("{month:?} is no month like 2026-11")))
}

fn month_of(scope: &Scope, today: Date) -> Result<Date> {
    match scope {
        Scope::Month(month) => month_start(month),
        _ => Ok(today.first_of_month()),
    }
}

/// The file an answer is kept in; `None` for kinds that are not costs.
pub fn cache_name(profile: &str, kind: Kind, scope: &Scope, today: Date) -> Option<String> {
    let current = today.strftime("%Y-%m");
    let month = |scope| {
        month_of(scope, today)
            .map(|date| date.strftime("%Y-%m").to_string())
            .unwrap_or_default()
    };
    Some(match (kind, scope) {
        (Kind::CostMonths, _) => format!("{profile}.months.{current}"),
        (Kind::CostServices, Scope::Tag { key, value }) => format!(
            "{profile}.tag.{key}={}.services.{current}",
            value.as_deref().unwrap_or_default()
        ),
        (Kind::CostServices, scope) => format!("{profile}.services.{}", month(scope)),
        (Kind::CostTags, _) => format!("{profile}.tags"),
        (Kind::CostTagValues, Scope::CostTag(key)) => format!("{profile}.tag.{key}.{current}"),
        _ => return None,
    })
}

/// A page of a cost list: from the cache if it is recent, else from Cost Explorer.
pub async fn list(
    client: &Client,
    cache: &Cache,
    profile: &str,
    kind: Kind,
    scope: &Scope,
    errors: &Errors,
) -> Result<Page> {
    let now = Timestamp::now();
    let today = today(now);
    let name = cache_name(profile, kind, scope, today)
        .ok_or_else(|| BackendError::Other(format!("{kind:?} is no cost list")))?;
    let items = match (kind, scope) {
        (Kind::CostTags, _) => {
            let tags = match cache.load(&name, now) {
                Some(tags) => tags,
                None => {
                    let tags = fetch_tags(client, errors).await?;
                    cache.store(&name, &tags, now);
                    tags
                }
            };
            tag_items(&tags)
        }
        _ => {
            let costs = match cache.load(&name, now) {
                Some(costs) => costs,
                None => {
                    let costs = fetch(client, kind, scope, today, errors).await?;
                    cache.store(&name, &costs, now);
                    costs
                }
            };
            match kind {
                Kind::CostMonths => month_items(&costs, today),
                _ => {
                    let complete = month_of(scope, today)? < today.first_of_month();
                    let tag = match scope {
                        Scope::CostTag(key) => Some(key.as_str()),
                        _ => None,
                    };
                    group_items(&costs, complete, tag)
                }
            }
        }
    };
    Ok(Page { items, next: None })
}

async fn fetch(
    client: &Client,
    kind: Kind,
    scope: &Scope,
    today: Date,
    errors: &Errors,
) -> Result<Costs> {
    let tomorrow = today
        .tomorrow()
        .map_err(|error| BackendError::Other(error.to_string()))?;
    let date = |date: Date| date.strftime("%Y-%m-%d").to_string();
    // the costs of one tag value
    let filter = match scope {
        Scope::Tag {
            key,
            value: Some(value),
        } => Some(
            Expression::builder()
                .tags(TagValues::builder().key(key).values(value).build())
                .build(),
        ),
        _ => None,
    };
    let (start, end, group) = match (kind, scope) {
        (Kind::CostMonths, _) => (today.first_of_month() - 11.months(), tomorrow, None),
        (Kind::CostServices, scope) => {
            let month = month_of(scope, today)?;
            (
                month - 1.month(),
                (month + 1.month()).min(tomorrow),
                Some(("SERVICE".to_owned(), GroupDefinitionType::Dimension)),
            )
        }
        (Kind::CostTagValues, Scope::CostTag(key)) => {
            let month = today.first_of_month();
            (
                month - 1.month(),
                tomorrow,
                Some((key.clone(), GroupDefinitionType::Tag)),
            )
        }
        _ => return Err(BackendError::Other(format!("{kind:?} is no cost list"))),
    };
    let period = DateInterval::builder()
        .start(date(start))
        .end(date(end))
        .build()
        .map_err(|error| BackendError::Other(error.to_string()))?;
    let mut costs = Costs {
        unit: String::new(),
        periods: Vec::new(),
        rows: Vec::new(),
    };
    let mut token = None;
    loop {
        let output = client
            .get_cost_and_usage()
            .time_period(period.clone())
            .granularity(Granularity::Monthly)
            .metrics(METRIC)
            .set_group_by(group.as_ref().map(|(key, kind)| {
                vec![
                    GroupDefinition::builder()
                        .key(key)
                        .r#type(kind.clone())
                        .build(),
                ]
            }))
            .set_filter(filter.clone())
            .set_next_page_token(token)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        for result in output.results_by_time() {
            let start = result
                .time_period()
                .map(|period| period.start().to_owned())
                .unwrap_or_default();
            let index = match costs.periods.iter().position(|p| *p == start) {
                Some(index) => index,
                None => {
                    costs.periods.push(start);
                    costs.periods.len() - 1
                }
            };
            let mut add = |key: &str, metric: Option<&aws_sdk_costexplorer::types::MetricValue>| {
                let Some(metric) = metric else { return };
                if costs.unit.is_empty() {
                    costs.unit = metric.unit().unwrap_or("USD").to_owned();
                }
                let amount: f64 = metric.amount().unwrap_or("0").parse().unwrap_or_default();
                let row = match costs.rows.iter().position(|(k, _)| k == key) {
                    Some(row) => row,
                    None => {
                        costs.rows.push((key.to_owned(), Vec::new()));
                        costs.rows.len() - 1
                    }
                };
                let amounts = &mut costs.rows[row].1;
                amounts.resize(amounts.len().max(index + 1), 0.0);
                amounts[index] += amount;
            };
            if group.is_none() {
                add("total", result.total().and_then(|total| total.get(METRIC)));
            }
            for item in result.groups() {
                add(
                    &item.keys().join(" "),
                    item.metrics().and_then(|metrics| metrics.get(METRIC)),
                );
            }
        }
        token = output.next_page_token().map(ToOwned::to_owned);
        if token.is_none() {
            break;
        }
    }
    let periods = costs.periods.len();
    for (_, amounts) in &mut costs.rows {
        amounts.resize(periods, 0.0);
    }
    Ok(costs)
}

async fn fetch_tags(client: &Client, errors: &Errors) -> Result<Vec<TagKey>> {
    let mut tags = Vec::new();
    let mut token = None;
    loop {
        let output = client
            .list_cost_allocation_tags()
            .status(CostAllocationTagStatus::Active)
            .max_results(1000)
            .set_next_token(token)
            .send()
            .await
            .map_err(|error| errors.sdk(error))?;
        tags.extend(output.cost_allocation_tags().iter().map(|tag| TagKey {
            key: tag.tag_key().to_owned(),
            kind: tag.r#type().as_str().to_owned(),
            last_used: tag.last_used_date().map(ToOwned::to_owned),
        }));
        token = output.next_token().map(ToOwned::to_owned);
        if token.is_none() {
            break;
        }
    }
    tags.sort_by_key(|tag| tag.key.to_lowercase());
    Ok(tags)
}

/// `$1,234.56`, or `1,234.56 EUR` for other currencies.
pub fn money(amount: f64, unit: &str) -> String {
    let cents = (amount.abs() * 100.0).round() as u64;
    let whole = (cents / 100).to_string();
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let sign = if amount < 0.0 && cents > 0 { "-" } else { "" };
    let number = format!("{grouped}.{:02}", cents % 100);
    match unit {
        "USD" | "" => format!("{sign}${number}"),
        unit => format!("{sign}{number} {unit}"),
    }
}

fn money_cell(amount: f64, unit: &str) -> Cell {
    Cell::number(money(amount, unit), (amount * 100.0).round() as i64)
}

/// How much more or less than before, in percent.
pub fn change(before: f64, now: f64) -> Cell {
    if before.abs() < 0.005 {
        return if now.abs() < 0.005 {
            Cell::empty()
        } else {
            Cell::text("new").tone(Tone::Warn)
        };
    }
    let percent = ((now - before) / before.abs() * 100.0).round() as i64;
    let tone = match percent {
        11.. => Tone::Warn,
        ..-10 => Tone::Good,
        _ => Tone::Muted,
    };
    let text = match percent {
        0 => "±0 %".to_owned(),
        1.. => format!("+{percent} %"),
        _ => format!("−{} %", -percent),
    };
    Cell::number(text, percent).tone(tone)
}

/// A bar `share` of the longest one, in eighths of a character.
fn bar(share: f64) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (share.clamp(0.0, 1.0) * BAR * 8.0).round() as usize;
    format!("{}{}", "█".repeat(eighths / 8), PARTS[eighths % 8])
}

/// The newest month first, with the change against the month before and a bar.
pub fn month_items(costs: &Costs, today: Date) -> Vec<Item> {
    let amounts = costs
        .rows
        .first()
        .map(|(_, a)| a.as_slice())
        .unwrap_or_default();
    let largest = amounts.iter().copied().fold(0.0, f64::max);
    let current = today.first_of_month().strftime("%Y-%m-%d").to_string();
    let mut items: Vec<Item> = costs
        .periods
        .iter()
        .zip(amounts)
        .enumerate()
        .map(|(index, (start, amount))| {
            let month = start.get(..7).unwrap_or(start);
            let partial = *start == current;
            let label = match month_start(month) {
                Ok(date) if partial => format!("{} so far", date.strftime("%b %Y")),
                Ok(date) => date.strftime("%b %Y").to_string(),
                Err(_) => month.to_owned(),
            };
            let before = index.checked_sub(1).and_then(|i| amounts.get(i));
            Item::new(
                month,
                &label,
                vec![
                    Cell {
                        text: label.clone(),
                        tone: Tone::Normal,
                        sort: SortValue::Text(month.to_owned()),
                    },
                    money_cell(*amount, &costs.unit),
                    match before {
                        Some(before) if !partial => change(*before, *amount),
                        _ => Cell::empty(),
                    },
                    Cell::number(
                        bar(if largest > 0.0 { amount / largest } else { 0.0 }),
                        (amount * 100.0).round() as i64,
                    )
                    .tone(if partial { Tone::Muted } else { Tone::Accent }),
                ],
            )
            .opens(Kind::CostServices, Scope::Month(month.to_owned()))
        })
        .collect();
    items.reverse();
    items
}

/// Services or tag values, the most expensive first. `tag` is the key, whose values come as `key$value`.
pub fn group_items(costs: &Costs, complete: bool, tag: Option<&str>) -> Vec<Item> {
    let amount = |amounts: &[f64], back: usize| {
        amounts
            .len()
            .checked_sub(1 + back)
            .and_then(|i| amounts.get(i))
            .copied()
            .unwrap_or_default()
    };
    let total: f64 = costs.rows.iter().map(|(_, a)| amount(a, 0)).sum();
    let mut rows: Vec<&(String, Vec<f64>)> = costs
        .rows
        .iter()
        .filter(|(_, a)| amount(a, 0).abs() >= 0.005 || amount(a, 1).abs() >= 0.005)
        .collect();
    rows.sort_by(|a, b| amount(&b.1, 0).total_cmp(&amount(&a.1, 0)));
    rows.into_iter()
        .map(|(key, amounts)| {
            let (now, before) = (amount(amounts, 0), amount(amounts, 1));
            let value = match tag {
                Some(tag) => key
                    .strip_prefix(tag)
                    .and_then(|rest| rest.strip_prefix('$'))
                    .unwrap_or(key),
                None => key,
            };
            let untagged = tag.is_some() && value.is_empty();
            let name = if untagged { "(untagged)" } else { value };
            let share = if total > 0.0 {
                now / total * 100.0
            } else {
                0.0
            };
            let mut item = Item::new(
                key,
                name,
                vec![
                    if untagged {
                        Cell::muted(name)
                    } else {
                        Cell::text(name)
                    },
                    money_cell(now, &costs.unit),
                    Cell::number(
                        if share > 0.0 && share < 1.0 {
                            "<1 %".to_owned()
                        } else {
                            format!("{share:.0} %")
                        },
                        (share * 100.0).round() as i64,
                    )
                    .tone(Tone::Muted),
                    money_cell(before, &costs.unit).tone(Tone::Muted),
                    if complete {
                        change(before, now)
                    } else {
                        Cell::empty()
                    },
                ],
            );
            // a tag value leads to the resources that carry it
            if let Some(tag) = tag
                && !untagged
            {
                item = item.opens(
                    Kind::TaggedResources,
                    Scope::Tag {
                        key: tag.to_owned(),
                        value: Some(value.to_owned()),
                    },
                );
            }
            item
        })
        .collect()
}

pub fn tag_items(tags: &[TagKey]) -> Vec<Item> {
    tags.iter()
        .map(|tag| {
            let used = tag.last_used.as_deref().and_then(|date| {
                date.parse::<Timestamp>().ok().or_else(|| {
                    date.get(..10)?
                        .parse::<Date>()
                        .ok()?
                        .to_zoned_datetime(TimeZone::UTC)
                        .ok()
                        .map(|zoned| zoned.timestamp())
                })
            });
            Item::new(
                &tag.key,
                &tag.key,
                vec![
                    Cell::text(&tag.key),
                    Cell::muted(if tag.kind == "AWSGenerated" {
                        "AWS"
                    } else {
                        "user-defined"
                    }),
                    Cell::time(used),
                ],
            )
            .opens(Kind::CostTagValues, Scope::CostTag(tag.key.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_as_the_console_writes_it() {
        assert_eq!(money(1234.567, "USD"), "$1,234.57");
        assert_eq!(money(0.004, "USD"), "$0.00");
        assert_eq!(money(-12.5, "USD"), "-$12.50");
        assert_eq!(money(1_000_000.0, "EUR"), "1,000,000.00 EUR");
    }

    #[test]
    fn changes_in_percent() {
        assert_eq!(change(100.0, 150.0).text, "+50 %");
        assert_eq!(change(100.0, 50.0).text, "−50 %");
        assert_eq!(change(100.0, 100.2).text, "±0 %");
        assert_eq!(change(0.0, 3.0).text, "new");
        assert_eq!(change(100.0, 150.0).tone, Tone::Warn);
        assert_eq!(change(100.0, 50.0).tone, Tone::Good);
    }

    #[test]
    fn bars_in_eighths() {
        assert_eq!(bar(1.0).chars().count(), 32);
        assert_eq!(bar(0.0), "");
        assert_eq!(bar(1.0 / 64.0), "▌");
    }

    fn costs() -> Costs {
        Costs {
            unit: "USD".into(),
            periods: vec!["2026-10-01".into(), "2026-11-01".into()],
            rows: vec![
                ("Project$".into(), vec![10.0, 5.0]),
                ("Project$shop".into(), vec![100.0, 120.0]),
                ("Project$old".into(), vec![0.0, 0.0]),
            ],
        }
    }

    #[test]
    fn tag_values_most_expensive_first() {
        let items = group_items(&costs(), true, Some("Project"));
        let names: Vec<&str> = items.iter().map(|item| item.name.as_str()).collect();
        assert_eq!(names, ["shop", "(untagged)"]);
        assert_eq!(items[0].cells[1].text, "$120.00");
        assert_eq!(items[0].cells[2].text, "96 %");
        assert_eq!(items[0].cells[4].text, "+20 %");
        assert!(
            group_items(&costs(), false, Some("Project"))[0].cells[4]
                .text
                .is_empty()
        );
    }

    #[test]
    fn months_newest_first_and_the_current_one_so_far() {
        let costs = Costs {
            unit: "USD".into(),
            periods: vec!["2026-10-01".into(), "2026-11-01".into()],
            rows: vec![("total".into(), vec![200.0, 150.0])],
        };
        let items = month_items(&costs, "2026-11-30".parse().unwrap());
        assert_eq!(items[0].name, "Nov 2026 so far");
        assert!(
            items[0].cells[2].text.is_empty(),
            "no change for a part of a month"
        );
        assert_eq!(items[1].name, "Oct 2026");
        assert_eq!(
            items[1].open,
            Some((Kind::CostServices, Scope::Month("2026-10".into())))
        );
    }

    #[test]
    fn cache_names_per_profile_and_month() {
        let today = "2026-11-30".parse().unwrap();
        assert_eq!(
            cache_name("p", Kind::CostServices, &Scope::Region, today).unwrap(),
            "p.services.2026-11"
        );
        assert_eq!(
            cache_name(
                "p",
                Kind::CostServices,
                &Scope::Month("2026-09".into()),
                today
            )
            .unwrap(),
            "p.services.2026-09"
        );
        let tag = Scope::Tag {
            key: "Project".into(),
            value: Some("shop".into()),
        };
        assert_eq!(
            cache_name("p", Kind::CostServices, &tag, today).unwrap(),
            "p.tag.Project=shop.services.2026-11"
        );
        assert_eq!(
            cache_name("p", Kind::S3Buckets, &Scope::Region, today),
            None
        );
    }

    #[test]
    fn the_cache_keeps_answers_for_six_hours() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(Some(dir.path().join("costs")));
        let now: Timestamp = "2026-11-30T12:00:00Z".parse().unwrap();
        cache.store("p.tag.a/b", costs(), now);
        assert_eq!(cache.load::<Costs>("p.tag.a/b", now), Some(costs()));
        let later = now + SignedDuration::from_hours(7);
        assert_eq!(cache.load::<Costs>("p.tag.a/b", later), None);
        cache.forget("p.tag.a/b");
        assert_eq!(cache.load::<Costs>("p.tag.a/b", now), None);
    }
}
