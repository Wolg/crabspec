# Security schemes

crabspec reads `components/securitySchemes` and each operation's `security` (or the document's), extracts the credentials, and enforces the spec's rules. Deciding who a credential belongs to is yours.

## The `Security` trait

Each scheme becomes a method on a generated `Security` trait:

```rust
impl Security for App {
    type Principal = User;

    async fn bearer_auth(
        &self,
        operation: Operation,
        token: &str,
        required_scopes: &[&str],
    ) -> Result<User, AuthError> {
        let user = self.verify_jwt(token).map_err(|_| AuthError::Invalid)?;
        if rt::has_scopes(required_scopes, &user.scopes) { Ok(user) } else { Err(AuthError::Forbidden) }
    }
}
```

| Scheme | Method receives |
|---|---|
| `http` `bearer`, `oauth2`, `openIdConnect` | `token: &str` from `Authorization: Bearer ...` |
| `http` `basic` | `username: &str, password: &str` (strictly decoded) |
| other `http` schemes | `credentials: &str` from `Authorization: <scheme> ...` |
| `apiKey` in a header, query parameter or cookie | `key: &str` |

`operation` says which operation is being called, for per-operation decisions. `required_scopes` are the scopes the matching requirement lists.

The methods have **no defaults**. A server with a secured operation doesn't compile until every scheme's check exists. `crabspec scaffold` writes stubs that reject every credential, so it compiles but stays closed until you write them.

`mutualTLS` can't be checked from the request: operations that require only it always answer `401`, and crabspec warns when generating.

## Results

| Your method returns | Meaning |
|---|---|
| `Ok(principal)` | Authenticated. The principal reaches the handler. |
| `Err(AuthError::Invalid)` | Bad credential: the request is rejected at once with `401` and `WWW-Authenticate` challenges for the accepted schemes. Later alternatives aren't tried. |
| `Err(AuthError::Forbidden)` | Valid, but not allowed (missing scopes). Later alternatives are still tried; if none succeeds, the answer is `403` (unless a later check returns `Invalid`, which answers `401`). |
| `Err(AuthError::Missing)` | Treat it as absent and try the next alternative. |
| `Err(AuthError::internal(e))` | The check itself failed (the session store is down): `500`, with `e` attached for logging as an `rt::ErrorSource`. |

Use `rt::constant_time_eq` to compare secrets, and `rt::has_scopes` to check scopes.

## The rules crabspec enforces

- **Alternatives** (several entries in `security`) are tried in order. The first that passes wins; see the table above for how failures end the search.
- **Schemes required together** (several schemes in one entry) must all pass. The first scheme's principal is used.
- **Optional authentication** (`{}` next to other alternatives) allows anonymous access only when the request carries no credential for the operation's schemes. A bad token never falls back to anonymous: it's a `401`.
- **No authentication** (`security: []`, or `security: [{}]`) turns authentication off for the operation: its request has no `auth` field, and credentials aren't checked.
- **Authentication runs before the body is read.** An unauthenticated client can't make the server parse a large body.
- **JSON bodies must say so** (`Content-Type: application/json`), so a cross-site page can't send one without a CORS preflight. Form and multipart bodies can be sent cross-site by any HTML form: an operation that accepts them and authenticates by cookie needs CSRF protection.
- An operation that names a scheme the spec doesn't declare can never pass that alternative, and crabspec warns when generating.

## In handlers

The caller arrives typed in the context, `ctx`:

```rust
async fn me(&self, ctx: Ctx<User>, _request: MeRequest) -> Result<MeResponse, Self::Error> {
    Ok(MeResponse::ok(Caller { name: ctx.auth.name }))
}
```

`ctx.auth` is `User` when authentication is required, and `Option<User>` when the spec also allows anonymous access. The request struct itself never changes when an operation gains or loses security.

A worked example with every scheme type is [`examples/secured`](../examples/secured).
