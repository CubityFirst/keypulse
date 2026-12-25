# Notes for agents

## Building on a shared computer

Several agents usually work on keypulse at once, each in its own worktree on one PC, beside other projects'
builds. More than half the time spent in cargo went on worktrees compiling every dependency again.

- **Run cargo as `python tools/cargo.py <what you'd give cargo>`.** It reuses dependencies other worktrees have
  built (with sccache), which makes a new worktree's first build about ten times less work. It also takes turns
  with keypulse's other worktrees: a build that says it's waiting hasn't hung.
- **Never build two worktrees into one target folder.** Cargo can't tell their keypulse apart, so it may run
  the other one's code and still report that every test passed. Leave `CARGO_TARGET_DIR` alone, or give each
  worktree its own. If a run reports fewer tests than you expect, check that first.
- **While you edit, run the tests you're changing:** `test history::`. Most of the full run's time is
  the `view::` tests, which lay out the whole window in an unoptimised build.
- **When you're done, run `test` and `clippy --all-targets` once each.** Run them again only if you
  change something, or a merge touches what you changed.
- **Keep the output:** `python tools/cargo.py test > <scratch file> 2>&1`, then search the file. Piping it into `tail` or
  `grep` hides the rest, and seeing that means running it again.
- **Use debug builds.** Only installing and updating need `--release`, since `src/install.rs` and
  `src/update.rs` turn themselves off in debug builds. A release build takes minutes.

## Not waiting on a busy computer

- **Read code with your own read and search tools,** not `cat`, `sed`, `tr` and `grep` in a shell. Each program
  in a shell command has to be started, and that queues when the computer is busy: in a run
  with 122 subagents, one shell read typically took 2 s (over 45 s for one in ten) and a chain of them 6 s. The
  read and search tools took 0.3 s.
- **Keep to three subagents at once.** With more, they wait for each other. Give each one the lines that matter
  instead of having every one read `src/view.rs`.
- **Don't `sleep` or loop until something finishes.** Run it in the background and get on with something else;
  you're told when it ends. For GitHub Actions, watch the pull request.
- **Check the exit code before trusting a result.** A build that failed at once also looks fast.

## Seeing it run

- **A screen:** build once with `python tools/cargo.py build`, then run
  `target/debug/keypulse.exe --snap <file>.png --scene <scene> --settle` for each one. It opens no window. The
  scenes are listed in the README. Take several at once, up to five at a time: five took 2 s instead of 9.
- **The app itself:** the user's own copy is nearly always running, and a second one hands over to it. Don't
  edit `APP_ID` to get round that. Run the debug build with these set:
  - `KEYPULSE_APP_ID=app.keypulse.test`, so it runs beside the user's copy
  - `KEYPULSE_DATA_DIR=<empty scratch folder>`, so it doesn't touch their counts
  - `KEYPULSE_ENDPOINT=http://localhost:9` and `KEYPULSE_TOKEN=kp_test`, so it uploads nothing and doesn't use
    their sign-in

  Don't change the server, sign in or hide words in a test copy: they change what the user has in Credential Manager.

## The Worker

In `worker/`: `npm ci` once per worktree, then `npm test` and `npm run typecheck`. They don't depend on each
other, so run both at once: that took 6 s instead of 15. Stop any `npm run dev` you start.
