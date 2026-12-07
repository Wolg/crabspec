//! `InvoiceItemsApi`: Paymenter's `Admin\InvoiceItemController`, in Rust.

use std::collections::HashMap;

use super::App;
use super::store::{self, Item};
use crate::api::models::*;
use crate::api::rt::{self, Ctx};
use crate::api::server::*;

/// Laravel's 422 for a rule the spec can't express (`exists:invoices,id`).
fn invalid(field: &str, message: &str) -> ValidationException {
    ValidationException {
        message: message.to_string(),
        errors: HashMap::from([(field.to_string(), vec![message.to_string()])]),
    }
}

impl InvoiceItemsApi for App {
    type Error = rt::Error;

    /// `GET /v1/admin/invoice-items`
    async fn index(&self, _ctx: Ctx<Self::Principal>, request: InvoiceItemsIndexRequest) -> Result<InvoiceItemsIndexResponse, Self::Error> {
        let store = self.store.lock().unwrap();
        let rows: Vec<&Item> = store
            .items
            .values()
            .filter(|i| request.filter_id.as_deref().is_none_or(|id| id.split(',').any(|id| id == i.id.to_string())))
            .collect();
        let page = store::paginate(rows, request.page, request.per_page);
        let query = [
            ("filter[id]", request.filter_id.clone()),
            ("sort", request.sort.clone()),
            ("include", request.include.clone()),
            ("per_page", Some(request.per_page.to_string())),
        ];
        let (first, last, prev, next) = store::links("/api/v1/admin/invoice-items", &page, &query);
        Ok(InvoiceItemsIndexResponse::Ok(InvoiceItemsIndexOkBody {
            data: page.rows.iter().map(|i| store::item_resource(i)).collect(),
            links: InvoiceItemsIndexOkBodyLinks { first, last, prev, next },
            meta: InvoiceItemsIndexOkBodyMeta {
                current_page: page.current,
                from: page.from,
                path: Some("/api/v1/admin/invoice-items".into()),
                per_page: page.per_page,
                to: page.to,
            },
            included: None,
        }))
    }

    /// `POST /v1/admin/invoice-items`: types and required fields are checked already; that
    /// the invoice exists is business logic.
    async fn store(&self, _ctx: Ctx<Self::Principal>, request: InvoiceItemsStoreRequest) -> Result<InvoiceItemsStoreResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        let body = request.body;
        if !store.invoices.contains_key(&body.invoice_id) {
            return Ok(InvoiceItemsStoreResponse::UnprocessableEntity(invalid("invoice_id", "The selected invoice id is invalid.")));
        }
        store.next_item += 1;
        let now = store::now();
        let item = Item {
            id: store.next_item,
            invoice_id: body.invoice_id,
            description: body.description,
            quantity: body.quantity,
            price: body.price,
            reference_type: body.reference_type.into_value(),
            reference_id: body.reference_id.into_value(),
            created_at: now.clone(),
            updated_at: now,
        };
        store.items.insert(item.id, item.clone());
        Ok(InvoiceItemsStoreResponse::Ok(InvoiceItemsStoreOkBody { data: store::item_resource(&item), included: None }))
    }

    /// `GET /v1/admin/invoice-items/{invoiceItem}`
    async fn show(&self, _ctx: Ctx<Self::Principal>, request: InvoiceItemsShowRequest) -> Result<InvoiceItemsShowResponse, Self::Error> {
        let store = self.store.lock().unwrap();
        Ok(match store.items.get(&request.invoice_item) {
            Some(item) => InvoiceItemsShowResponse::Ok(InvoiceItemsShowOkBody { data: store::item_resource(item), included: None }),
            None => InvoiceItemsShowResponse::NotFound(store::not_found("InvoiceItem", request.invoice_item)),
        })
    }

    /// `PUT /v1/admin/invoice-items/{invoiceItem}`
    async fn update(&self, _ctx: Ctx<Self::Principal>, request: InvoiceItemsUpdateRequest) -> Result<InvoiceItemsUpdateResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        let Some(item) = store.items.get_mut(&request.invoice_item) else {
            return Ok(InvoiceItemsUpdateResponse::NotFound(store::not_found("InvoiceItem", request.invoice_item)));
        };
        if let Some(body) = request.body {
            if let Some(description) = body.description {
                item.description = description;
            }
            if let Some(quantity) = body.quantity {
                item.quantity = quantity;
            }
            if let Some(price) = body.price {
                item.price = price;
            }
            if let Some(reference_type) = body.reference_type {
                item.reference_type = Some(reference_type);
            }
            if let Some(reference_id) = body.reference_id {
                item.reference_id = Some(reference_id);
            }
            item.updated_at = store::now();
        }
        Ok(InvoiceItemsUpdateResponse::Ok(InvoiceItemsUpdateOkBody { data: store::item_resource(item), included: None }))
    }

    /// `DELETE /v1/admin/invoice-items/{invoiceItem}`
    async fn destroy(&self, _ctx: Ctx<Self::Principal>, request: InvoiceItemsDestroyRequest) -> Result<InvoiceItemsDestroyResponse, Self::Error> {
        let mut store = self.store.lock().unwrap();
        Ok(match store.items.remove(&request.invoice_item) {
            Some(_) => InvoiceItemsDestroyResponse::NoContent,
            None => InvoiceItemsDestroyResponse::NotFound(store::not_found("InvoiceItem", request.invoice_item)),
        })
    }
}
