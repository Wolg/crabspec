//! The in-memory data, and the JSON:API shapes Paymenter's Laravel resources return.

use std::collections::BTreeMap;

use crate::api::models::*;

#[derive(Debug, Clone)]
pub struct Invoice {
    pub id: i64,
    pub user_id: i64,
    pub currency_code: String,
    pub due_at: Option<String>,
    pub status: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub id: i64,
    pub invoice_id: i64,
    pub description: String,
    pub quantity: i64,
    pub price: f64,
    pub reference_type: Option<String>,
    pub reference_id: Option<i64>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Default)]
pub struct Store {
    pub next_invoice: i64,
    pub next_item: i64,
    pub invoices: BTreeMap<i64, Invoice>,
    pub items: BTreeMap<i64, Item>,
}

impl Store {
    pub fn items_of(&self, invoice: i64) -> impl Iterator<Item = &Item> {
        self.items.values().filter(move |item| item.invoice_id == invoice)
    }
}

/// Laravel's message for a missing route-model binding.
pub fn not_found(model: &str, id: i64) -> ModelNotFoundException {
    ModelNotFoundException { message: format!("No query results for model [Paymenter\\Models\\{model}] {id}") }
}

/// `?include=items,user`: whether `name` was asked for.
pub fn includes(include: &Option<String>, name: &str) -> bool {
    include.as_deref().is_some_and(|list| list.split(',').any(|i| i.trim() == name))
}

/// A page of `rows`, numbered from 1, the way Laravel's paginator reports it.
pub struct Page<T> {
    pub rows: Vec<T>,
    pub current: i64,
    pub per_page: i64,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub last: i64,
}

/// Any `page` and `per_page` the spec allows (any `i64`) work: the arithmetic is done in
/// `i128`, so `?page=9223372036854775807` is just an empty page, never an overflow.
pub fn paginate<T>(all: Vec<T>, page: Option<i64>, per_page: i64) -> Page<T> {
    let per_page = per_page.max(1);
    let current = page.unwrap_or(1).max(1);
    let total = all.len() as i128;
    let skip = (i128::from(current) - 1) * i128::from(per_page);
    let rows: Vec<T> = if skip >= total {
        Vec::new()
    } else {
        all.into_iter().skip(skip as usize).take(usize::try_from(per_page).unwrap_or(usize::MAX)).collect()
    };
    let from = (!rows.is_empty()).then(|| skip as i64 + 1);
    let to = from.map(|from| from + rows.len() as i64 - 1);
    let last = ((total + i128::from(per_page) - 1) / i128::from(per_page)).max(1) as i64;
    Page { rows, current, per_page, from, to, last }
}

/// `first`, `last`, `prev` and `next` links. Like Laravel's paginator (`withQueryString`),
/// they keep the request's other query parameters (`query`: filters, sort, include,
/// per_page) and only change `page`.
pub fn links(path: &str, page: &Page<impl Sized>, query: &[(&str, Option<String>)]) -> (Option<String>, Option<String>, Option<String>, Option<String>) {
    let kept: String = query
        .iter()
        .filter_map(|(name, value)| value.as_ref().map(|v| format!("{}={}&", encode(name), encode(v))))
        .collect();
    let url = |n: i64| format!("{path}?{kept}page={n}");
    let prev = (page.current > 1).then(|| url(page.current - 1));
    let next = (page.current < page.last).then(|| url(page.current + 1));
    (Some(url(1)), Some(url(page.last)), prev, next)
}

/// Percent-encoding for a query component (`filter[status]` is `filter%5Bstatus%5D`).
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn invoice_resource(invoice: &Invoice, store: &Store) -> InvoiceResource {
    InvoiceResource {
        id: invoice.id.to_string(),
        r#type: InvoiceResourceType,
        attributes: Some(InvoiceResourceAttributes {
            id: invoice.id,
            status: invoice.status.clone(),
            currency_code: invoice.currency_code.clone(),
            due_at: invoice.due_at.clone(),
            updated_at: Some(invoice.updated_at.clone()),
            created_at: Some(invoice.created_at.clone()),
        }),
        relationships: Some(InvoiceResourceRelationships {
            user: Some(InvoiceResourceUser {
                data: Some(UserResourceIdentifier { r#type: UserResourceIdentifierType, id: invoice.user_id.to_string() }),
            }),
            items: Some(InvoiceResourceItems {
                data: store
                    .items_of(invoice.id)
                    .map(|item| InvoiceItemResourceIdentifier { r#type: InvoiceItemResourceIdentifierType, id: item.id.to_string() })
                    .collect(),
            }),
        }),
    }
}

pub fn item_resource(item: &Item) -> InvoiceItemResource {
    InvoiceItemResource {
        id: item.id.to_string(),
        r#type: InvoiceItemResourceType,
        attributes: Some(InvoiceItemResourceAttributes {
            id: item.id,
            description: Some(item.description.clone()),
            quantity: item.quantity,
            // Laravel serializes decimal columns as strings.
            price: format!("{:.2}", item.price),
            reference_type: item.reference_type.clone(),
            reference_id: item.reference_id,
            updated_at: Some(item.updated_at.clone()),
            created_at: Some(item.created_at.clone()),
        }),
        relationships: None,
    }
}

/// The current time in RFC 3339, as Laravel serializes timestamps.
pub fn now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000000Z", rem / 3600, rem % 3600 / 60, rem % 60)
}
