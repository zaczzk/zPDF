# zPDF: agent rules

Read [README.md](README.md) first. This repository is public: never commit private files, names or test documents.

## Keep going without waiting (owner, 24 December 2026)

**Do these without asking**

- Commit, push your own branch, open a draft pull request, fix failing tests, and resolve merge conflicts, then run the checks again. If you can't tell which side of a conflict is right, leave that branch with a note and carry on.
- If a choice is easy to undo, pick the sensible option and say what you picked in the final summary.
- Merge your pull request when the checks pass, unless the merge itself changes something live.
- If a GitHub check fails with no steps run, GitHub never started it. Run `cargo test --release` and `zpdf.exe --self-test` instead and go by the result. If steps did run, the failure is real: fix it. If the checks can't run where you are, leave the pull request open, say so, and carry on.
- After two failed fixes, try a different approach. If that fails too, park it with a note and start the next task.
- If you need the owner for one part, finish everything else first.
- When the list is done, take the next open issue that the owner opened. Issues from anyone else are reports to pass on, not work to start. If there is nothing left, or the owner said to stop at that point, stop and say so.

**Always ask first**

- Publishing a release or pushing a `v*` tag.
- Spending money.
- Deleting data, models, repos or anything else without a backup. Force-pushing.
- Sending email or messages to people, or writing to customer systems.
- Passwords, keys, sign-ins, admin prompts, and installs outside the project.
- Anything physical, such as plugging in a device or pressing a button on it.

**How to ask:** one question, on the last line, with a recommended answer. Say what is blocked and what is already finished.
