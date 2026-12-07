//! `InvoicesApi`: Paymenter's `Admin\InvoiceController`, in Rust. The signatures came from
//! `crabspec scaffold`; parsing, validation, auth and the JSON:API envelopes are generated.

use super::App;
use super::store::{self, Invoice};
use crate::api::models::*;
use crate::api::rt::{self, Ctx};
use crate::api::server::*;

impl InvoicesApi for App {
    type Error = rt::Error;

    /// `GET /v1/admin/invoices`: `?filter[status]=paid&include=items&page=2`.
    async fn index(&self, _ctx: Ctx<Self::Principal>, request: InvoicesIndexRequest) -> Result<InvoicesIndexResponse, Self::Error> {
        let store = self.store.lock().unwrap();
        let filter = |value: &str, wanted: &Option<String>| wanted.as_deref().is_none_or(|w| w.split(',').any(|w| w == value));
        let mut rows: Vec<&Invoice> = store
            .invoices
            .values()
            .filter(|i| filter(&i.id.to_string(), &request.filter_id))
            .filter(|i| filter(&i.status, &request.filter_status))
            .filter(|i| filter(&i.currency_code, &request.filter_currency_code))
            .filter(|i| filter(&i.user_id.to_string(), &request.filter_user_id))
            .collect();
        if request.sort.as_deref() == Some("-id") {
            rows.reverse();
        }
        let page = store::paginate(rows, request.page, request.per_page);
        let query = [
            ("filter[id]", request.filter_id.clone()),
            ("filter[currency_code]", request.filter_currency_code.clone()),
            ("filter[user_id]", request.filter_user_id.clone()),
            ("filter[status]", request.filter_status.clone()),
            ("sort", request.sort.clone()),
            ("include", request.include.clone()),
            ("per_page", Some(request.per_page.to_string())),
        ];
        let (first, last, prev, next) = store::links("/api/v1/admin/invoices", &page, &query);
        let included = store::includes(&request.include, "items").then(|| {
            page.rows
                .iter()
                .flat_map(|i| store.items_of(i.id))
                .map(|item| InvoicesIndexOkBodyIncludedItem::InvoiceItemResource(store::item_resource(item)))
                .collect()
        });
        Ok(InvoicesIndexResponse::Ok(InvoicesIndexOkBody {
            data: page.rows.iter().map(|i| store::invoice_resource(i, &store)).collect(),
            links: InvoicesIndexOkBodyLinks { first, last, prev, next },
            meta: InvoicesIndexOkBodyMeta {
                current_page: page.current,
                from: page.from,
                path: Some("/api/v1/admin/invoices".into()),
                per_page: page.per_page,
                to: page.to,
            },
            included,
        }))
    }

    /// `POST /v1/admin/invoices`: `status` is already one of draft/pending/paid/cancelled and
    /// `due_at` a valid date-time.
    async fn store(&self, _ctx: Ctx<Self::Principal>, request: InvoicesStoreRequest) -> Result<InvoicesStoreResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        store.next_invoice += 1;
        let now = store::now();
        let body = request.body;
        let invoice = Invoice {
            id: store.next_invoice,
            user_id: body.user_id,
            currency_code: body.currency_code,
            due_at: body.due_at.into_value(),
            status: body.status.to_string(),
            created_at: now.clone(),
            updated_at: now,
        };
        store.invoices.insert(invoice.id, invoice.clone());
        Ok(InvoicesStoreResponse::Ok(InvoicesStoreOkBody { data: store::invoice_resource(&invoice, &store), included: None }))
    }

    /// `GET /v1/admin/invoices/{invoice}`
    async fn show(&self, _ctx: Ctx<Self::Principal>, request: InvoicesShowRequest) -> Result<InvoicesShowResponse, Self::Error> {
        let store = self.store.lock().unwrap();
        let Some(invoice) = store.invoices.get(&request.invoice) else {
            return Ok(InvoicesShowResponse::NotFound(store::not_found("Invoice", request.invoice)));
        };
        let included = store::includes(&request.include, "items").then(|| {
            store
                .items_of(invoice.id)
                .map(|item| InvoicesShowOkBodyIncludedItem::InvoiceItemResource(store::item_resource(item)))
                .collect()
        });
        Ok(InvoicesShowResponse::Ok(InvoicesShowOkBody { data: store::invoice_resource(invoice, &store), included }))
    }

    /// `PUT /v1/admin/invoices/{invoice}`: only the fields sent change; `due_at: null` clears it.
    async fn update(&self, _ctx: Ctx<Self::Principal>, request: InvoicesUpdateRequest) -> Result<InvoicesUpdateResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        let Some(invoice) = store.invoices.get_mut(&request.invoice) else {
            return Ok(InvoicesUpdateResponse::NotFound(store::not_found("Invoice", request.invoice)));
        };
        if let Some(body) = request.body {
            if let Some(user_id) = body.user_id {
                invoice.user_id = user_id;
            }
            if let Some(code) = body.currency_code {
                invoice.currency_code = code;
            }
            body.due_at.patch(&mut invoice.due_at);
            if let Some(status) = body.status {
                invoice.status = status.to_string();
            }
            invoice.updated_at = store::now();
        }
        let invoice = invoice.clone();
        Ok(InvoicesUpdateResponse::Ok(InvoicesUpdateOkBody { data: store::invoice_resource(&invoice, &store), included: None }))
    }

    /// `DELETE /v1/admin/invoices/{invoice}`: removes its items too, like the cascade in
    /// Paymenter's migrations.
    async fn destroy(&self, _ctx: Ctx<Self::Principal>, request: InvoicesDestroyRequest) -> Result<InvoicesDestroyResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        if store.invoices.remove(&request.invoice).is_none() {
            return Ok(InvoicesDestroyResponse::NotFound(store::not_found("Invoice", request.invoice)));
        }
        store.items.retain(|_, item| item.invoice_id != request.invoice);
        Ok(InvoicesDestroyResponse::NoContent)
    }
}
