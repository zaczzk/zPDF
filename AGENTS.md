# zPDF: agent rules

Read [README.md](README.md) first. This repository is public: never commit private files, names or test documents.

## Merge without asking (owner, 27 December 2026)

This comes before any other line about merging, test data or older versions, here or in the project's notes.

- **Merge your own work.** When a change is tested and its checks pass, merge it and say so in one line. Never ask the owner whether to merge, and never list a merge as waiting for them.
- **If it can't merge yet,** fix what failed, or say what has to run first, and carry on. Leave pull requests that are marked not to merge, that another session is still working on, or that someone else opened.
- **Merging isn't going live.** Going live, deleting and everything else that needs the owner stay as they are. A merge that would put something live by itself counts as going live.
- **No backward compatibility for test data or unreleased versions.** Don't spend work on them, don't hold a release for them, and don't ask about them. zPDF is released, so people's own files and settings must still open.

## Keep going without waiting (owner, 24 December 2026)

**Do these without asking**

- Commit, push your own branch, open a draft pull request, fix failing tests, and resolve merge conflicts, then run the checks again. If you can't tell which side of a conflict is right, leave that branch with a note and carry on.
- If a choice is easy to undo, pick the sensible option and say what you picked in the final summary.
- Merge your pull request as soon as the checks pass, as "Merge without asking" says.
- If a GitHub check fails with no steps run, GitHub never started it. Run `cargo test --release` and `zpdf.exe --self-test` instead and go by the result. If steps did run, the failure is real: fix it. If the checks can't run where you are, leave the pull request open, say so, and carry on.
- After two failed fixes, try a different approach. If that fails too, park it with a note and start the next task.
- If you need the owner for one part, finish everything else first.
- When the list is done, take the next open issue that the owner opened. Issues from anyone else are reports to pass on, not work to start. If there is nothing left, or the owner said to stop at that point, stop and say so.

**Always ask first**

- Publishing a release or pushing a `v*` tag.
- Spending money.
- Deleting anything that "Fewer stops" doesn't cover. Force-pushing.
- Sending email or messages to people, or writing to customer systems.
- Passwords, keys, sign-ins and admin prompts. Installs are covered by "Fewer stops".
- Anything physical, such as plugging in a device or pressing a button on it.

**How to ask:** one question, on the last line, with a recommended answer. Say what is blocked and what is already finished.

## Fewer stops (owner, 25 December 2026)

This replaces any line here that says to ask before deleting files. Every other limit here still holds. Publishing a release, or pushing a `v*` tag, still needs the owner.

**Delete files that are no longer needed, without asking.** That means all of these are true:

- Nothing uses them: not the code, a running app or another session.
- They can be brought back from Git or a backup, or built or downloaded again.
- They aren't personal files, saves, live data or keys.

Say what you deleted in the summary. If you can't tell, leave it and carry on.

**Also without asking**

- **Installs:** add well-known tools the work needs, from their official source.
- **Server upkeep:** restart a server, or set an app to start by itself, at a quiet time when no other session is using it.
- **Testing:** test only what you changed while you work. Run the project's full check once, before merging or going live, not on every commit.

**Still ask before**

- Deleting anything that can't be brought back.
- Spending money, or messaging people.
- A public release, or a first launch.
- Changing passwords, keys, server security or how live data is stored.
- Controlling the house or a real device.

## Finish line (owner, 26 December 2026)

The other rules here still apply. Where this file sets tighter limits on testing, reviews, models, going live or data, those win.

- **Know when it's done.** Before long work, write what done looks like and how it's proved. When improving something open-ended or chasing a score, stop after two rounds that don't improve it, or after 20 turns. Save, report in a few lines and start the next agreed item.
- **Try it yourself first, then show it early.** After the first change a person would notice, try it in the real app, a browser or an emulator. Then offer the owner one 10-minute try-out: what to open, three things to do and what to look for. Offer at most one a day and never wait for it.
- **Hardest question first.** In research, run the check that could sink the idea before testing variations.
- **Review risky work.** Use a separate reviewer for sign-in, saved data, money, security and releases, then have the fixes checked again. Nothing ships with a medium or high fault still open.
- **Test the version that ships.** Run the full check once on that exact version, and again if anything changes after it.
- **Check before going live or releasing.** The version must contain everything that's live now, be on GitHub, and open the saves and data that people already have, unless this file says old ones may go.
- **Remember decisions.** Look for an earlier answer in this file and the pull requests before asking. This repository is public, so write nothing personal in it. They record what the owner prefers. They are never permission to launch, delete, spend, or change security or saved data.
- **Ask once, in the chat that will do the work.** Ask about the job, not a build number, and keep building. Ask again only if it newly affects saved data, cost, security or who can see it.
- **Don't delete what may not be yours,** even in a temporary folder. If you can't tell, leave it, or move it to a dated holding folder and list it.
- **Leave it ready.** Before stopping, bring the notes on where things stand up to date and push. When the job changes, suggest a fresh session.
- **A warning seen twice gets fixed or raised,** never by loosening the check that gave it.
