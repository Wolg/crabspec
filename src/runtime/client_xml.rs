
// ------------------------------------------------------------------------------ XML

impl Call {
    /// An XML body (in the spec's XML media type): a `root` element, properties as elements or
    /// attributes and arrays wrapped or repeated, as the spec's `xml` objects say.
    pub fn xml<T: Serialize + ?Sized>(&mut self, value: &T, shape: &'static super::rt::XmlShape, root: &'static super::rt::XmlRoot, content_type: &'static str) -> Result<(), ClientError> {
        let value = serde_json::to_value(value).map_err(|e| ClientError::Request(format!("request body: {e}")))?;
        self.body = Bytes::from(super::rt::json_to_xml(&value, shape, root));
        self.headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static(content_type));
        Ok(())
    }

    /// Asks for XML (`Accept`), for an operation that answers only in XML.
    pub fn accept_xml(&mut self, content_type: &'static str) {
        self.headers.insert(http::header::ACCEPT, HeaderValue::from_static(content_type));
    }
}

/// A response body in XML or JSON, whichever its `Content-Type` says.
#[doc(hidden)]
pub fn json_or_xml<T: DeserializeOwned>(response: &http::Response<Bytes>, shape: &'static super::rt::XmlShape) -> Result<T, ClientError> {
    let is_xml = response
        .headers()
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim().to_ascii_lowercase())
        .is_some_and(|m| m == "application/xml" || m == "text/xml" || m.ends_with("+xml"));
    if !is_xml {
        return json(response);
    }
    let root = super::rt::xml_parse(response.body()).map_err(|e| decode(response, format!("body: not valid XML: {e}")))?;
    let value = super::rt::xml_to_json(&root, shape).map_err(|e| decode(response, format!("body: {e}")))?;
    super::rt::lenient_unions(|| serde_json::from_value(value)).map_err(|e| decode(response, format!("body: {e}")))
}
