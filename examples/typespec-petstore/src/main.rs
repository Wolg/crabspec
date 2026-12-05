#[tokio::main]
async fn main() -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000").await?;
    println!("pet store listening on http://{}", listener.local_addr()?);
    axum::serve(listener, typespec_petstore::app()).await
}
