Output demo.gif
Set Shell bash
Set FontSize 17
Set Width 1320
Set Height 720
Set Padding 24
Set Theme "Catppuccin Mocha"
Set TypingSpeed 35ms
Env PATH "~/git/crabspec/target/release:~/.rustup/toolchains/stable-aarch64-apple-darwin/bin:/opt/homebrew/bin:/usr/bin:/bin"
Env CARGO_BUILD_JOBS "2"
Hide
Type "cd DEMO_DIR && rm -rf src/api src/handlers src/memory && export PS1='$ ' && clear"
Enter
Show
Type "sed -n '/NewTodo:/,/default/p' openapi.yaml"
Enter
Sleep 1.5s
Type "crabspec generate openapi.yaml -o src/api --module"
Enter
Sleep 1.2s
Type "crabspec scaffold openapi.yaml -o src/handlers --handlers crabspec.handlers.yaml 2>&1 | head -2"
Enter
Sleep 0.8s
Type "crabspec handlers 2>&1 | head -1"
Enter
Sleep 1.2s
Type "cargo run -q >/dev/null &"
Enter
Sleep 9s
Type `curl -s localhost:3000/todos -d '{"title":"Ship crabspec"}' -H 'content-type: application/json' | jq -c`
Enter
Sleep 1.5s
Type `curl -s localhost:3000/todos -d '{"title":""}' -H 'content-type: application/json' | jq -c`
Enter
Sleep 1.5s
Type "curl -s localhost:3000/todos | jq -c"
Enter
Sleep 3s
Hide
Type "kill %1"
Enter
