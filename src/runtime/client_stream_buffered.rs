
/// The body for reqwest. Without files in the API, a stream body is only bytes.
fn reqwest_body(body: StreamBody) -> Result<reqwest::Body, ClientError> {
    Ok(reqwest::Body::from(body.read_all()?))
}
