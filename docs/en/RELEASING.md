# Releasing

Follow this guide for hayate-kumihan.
hayate-kumihan is a library, so all it distributes is a tag and the notes of a GitHub release.

## Versioning, compatibility, and responsibilities

### Versions

- Use `X.Y.Z` semantic versions. While the version is 0.x, increment Y when you change the public API or a calculation that gives saved records their meaning (for example, `0.1.x` → `0.2.0`), and increment Z for backward-compatible additions and bug fixes.
- From 1.0.0 on, increment X for an incompatible change, Y for a new feature, and Z for a bug fix.
- The version is independent of Hayate Reader and Hayate Library, and there is no rule to release the same version on the same day.
- When you change the public API, such as the display-list types, increment Y while the version is 0.x, and describe how callers must adapt under “Before updating” in the release notes.

### Calculations that give saved records their meaning

Change a calculation that gives saved records their meaning only when the result gets better, and only after release.
The places that an app's saved reading positions and the like point to are determined by how character positions are counted (a chapter's text is counted in Unicode scalar values), how CFIs are built and read (`cfi.rs`), the Aozora Bunko conversion and how its title, author and identifier are read (`aozora/`), the list of chapters and `spine_index`, and how the kind of a ZIP is told, so changing them would make saved records point to other places.
The records that Hayate Reader saved were built by putting Reader's `TextPositionMap` on top of this way of counting character positions.
The way chapters and pages are counted under `NonLinear::InFlow` (the progress that Hayate Reader saves counts `linear="no"` chapters too) is also one of the calculations that determine what saved records point to.
When you change one, increment Y, prepare a way to migrate the records saved by the previous version, and add a pair of a saved record and the same record after migration as a sample of the migration.
Do not rewrite the samples of the written shape (`crates/kumihan/tests/serde-golden/<version>/`) of a released version; when the shape changes, add a folder for the new version.
Describe how to migrate in the release notes and the documentation.
The Aozora Bunko conversion must stay byte for byte the same as the frozen sample (`tests/aozora-reader/reader-output.json`).
The promise about CFIs covers only EPUB and Aozora Bunko.
Before you change them, check that the shared samples (`aozora-header.json` and `zip-kind.json` in `tests/vectors/`) still give the same result as Hayate Reader and Hayate Library.

`PaginationCache`, which saves page boundaries, raises `PaginationCache::FORMAT` whenever a change moves the page boundaries or changes how the font environment key is made, and it refuses records of an earlier version without reading them.
The font part of the layout environment key (`LayoutEnvironmentKey`) tells different fonts apart; it does not detect that someone rewrote a record, and it cannot tell apart a system font that was updated in place while keeping its name, weight, style, width and face index. Fonts you load yourself are told apart by the order you added them, and a font you load after a book was closed can take a place before the fonts you loaded earlier, so the key follows the order they really have.
The order of the fonts of the system is not told apart, so in the rare case where that order decides which font stands in for another, one key can go with different page boundaries.

### Responsibilities and permission

- The maintainer is the repository owner (hayatedayon), and users are people who use this library.
- Agents can make changes and commits on work branches, run tests, and prepare drafts.
- The maintainer pushes, merges PRs, manages tags, edits release descriptions, deletes remote branches, and changes repository settings personally or explicitly authorizes an agent to perform the specific action.
- Get permission for each action and ask again for subsequent actions.
- Never move or delete a published tag.

When you decide to publish to crates.io, add the steps to this guide.
The library is not published there now, and there are no steps.

## Release steps

### 1. Create a work branch

Create `work/release-X.Y.Z` from `main` and commit your changes on that branch.

### 2. Update the user-facing documents

Reflect changes that users can see in [README.md](../../README.md), [README.en.md](../../README.en.md), and `crates/kumihan/docs/`, polish the Japanese with tsuzuri, and then update the English by following “English documentation.”
If the layout, the development commands, or the CI jobs change, update [CONTRIBUTING.md](../../CONTRIBUTING.md).

### 3. Bump the version

Change `version` under `[workspace.package]` in `Cargo.toml`, run `cargo check --workspace` to bring the three crates in `Cargo.lock` to the same version, and commit with `chore(release): バージョンを X.Y.Z に上げる`.

### 4. Open a PR

Title the PR `chore(release): X.Y.Z を公開する` and use for the description the same body as the merge commit, written with tsuzuri as described in “Commit messages.”

### 5. Check the conditions for releasing

Proceed only when all of the following hold.

- All CI checks on the PR pass, and if a failure passed on rerun, investigate the cause of the first failure. If you cannot find the cause, tell the maintainer and ask for a decision.
- On your machine, `cargo +1.96 test --workspace --locked` passes, and `cargo deny check` passes.
- If a calculation that gives saved records their meaning changed, Y has been incremented, and the release notes and the documentation describe how to migrate.
- If the public API changed, Y has been incremented, and “Before updating” in the release notes describes how callers must adapt.
- `tools/public-api.sh --check` passes, and `docs/public-api.txt` matches the current public API. CI runs this check too, so run it on your machine before the release to find the cause early if it fails.
- The minimum Rust version for which `cargo +1.96` passes is the same in `rust-version` in `Cargo.toml`, CI, the READMEs, CONTRIBUTING, and AGENTS.
- Check with `gh workflow list --all` that the scheduled run is `active`, and if it is `disabled_inactivity`, restore it with `gh workflow enable <file name>`. In a public repository, scheduled runs stop after 60 days without activity.

### 6. Merge the PR

After getting the maintainer's confirmation, create the merge commit with `gh pr merge --merge --subject "chore(release): X.Y.Z を公開する" --body-file …` and bring it into `main`.
Do not squash or rebase when merging, and after merging, check that CI passes on `main`.

### 7. Tag the release

Right before tagging, get the maintainer's confirmation, then create the annotated tag `vX.Y.Z` on the merge commit and push it.
The tag message is `hayate-kumihan X.Y.Z`.
There are no files to distribute, and pushing the tag does not start any publishing process.

### 8. Post the release notes

After you push the tag, the maintainer creates the release with `gh release create vX.Y.Z --verify-tag --title "hayate-kumihan X.Y.Z" --notes-file …`, using notes written with tsuzuri as described in “Release notes.”
Do not attach files.

### 9. Check the published release

Check the following.

- `gh release view vX.Y.Z --json tagName,isDraft,isPrerelease` shows that the release is neither a draft nor a prerelease.
- `git ls-remote origin 'refs/tags/vX.Y.Z^{}'` points to the merge commit.
- Every link in the notes to a document or file is pinned to the appropriate tag.

### 10. Keep the drafts and records

Keep the drafts of the commit, the PR, and the release notes, and the tsuzuri records, outside the repository, and keep the contents of the drafts consistent with the published text.

## Problems after release

### When a problem is found after release

1. After getting the maintainer's confirmation, use `gh release edit` to add Japanese and English warnings to the top of the notes for the affected version, describing the symptoms, who is affected, and how to avoid it. Once you release the fixed version, add a link to it in the warning.
2. Release a fixed version with Z incremented soon, and list the affected version under “Bug fixes” in its notes.
3. If the problem concerns users' data, such as saved records pointing to the wrong place, add a notice to `README.md` and `README.en.md` too, and remove it once the fixed version is out.

## Commit messages

Follow [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/).

| Type | Use it for |
| --- | --- |
| `feat` | Adding or changing what users of the library can do |
| `fix` | Fixing a bug |
| `perf` | Improving speed or memory use |
| `refactor` | Restructuring code without changing behavior |
| `test` | Changing only tests |
| `docs` | Changing only documentation |
| `build` | Changing dependencies or build settings, including Dependabot updates |
| `ci` | Changing workflows |
| `chore(release)` | Bumping the version or preparing a release |
| `chore` | Tools and templates that are part of neither the library nor CI, such as `chore(tools)` for the tools in `tools/` and `chore(github)` for issue templates |

- Use a scope such as `kumihan`, `render`, `cli`, `epub`, `layout`, `search`, `formats`, or `tools` to indicate the area changed, and omit it for broad changes.
- Write the subject in the Japanese plain form (常体), end it with a verb such as “〜する” without a period, and follow the pattern in `fix(epub): 壊れた目次を開いても落ちないようにする`. The subjects of Dependabot's commits and the auto-merge commits are the English ones that Dependabot writes (see “Dependabot PRs”).
- Write the body in the Japanese plain form (常体) and explain the problem and its cause, how you changed it, and how you checked it, including test types and counts.
- For a breaking change, such as a change to the public API or to what saved records mean, mark the type with `!` and include a `BREAKING CHANGE:` footer.
- Write every commit message with tsuzuri and keep the records outside the repository, since a merge commit keeps work-branch commits in `main`. Dependabot's commits and the auto-merge commits are the exception described in “Dependabot PRs.”
- Fold temporary local commits such as fixups into their intended commits before pushing.
- Use two paragraphs for the release merge commit body, with the main changes and their reasons first and the Rust versions checked and test counts second.
- Keep references to work-branch-only commits and private records out of public messages and documents.

### Co-author credit for agents

For an agent-authored commit, leave one blank line before the co-author line at the end of the message and use the name of the model that actually wrote it.
If several agents contributed, add a line for each.
For Claude, use the model name as displayed, including its leading `Claude`, as in `Claude Opus 5.5`.

| Agent | Co-author line | Example model name |
| --- | --- | --- |
| Claude (Claude Code) | `Co-Authored-By: <model> <noreply@anthropic.com>` | `Claude Opus 5.5` |
| Codex | `Co-Authored-By: <model> (Codex) <noreply@openai.com>` | `GPT-6.2-Sol` |
| Antigravity | `Co-Authored-By: <model> (Antigravity) <noreply@google.com>` | `Gemini 4 Neon` |
| OpenCode | `Co-Authored-By: <model> (OpenCode) <noreply@opencode.ai>` | `Qwen3.8-Flash-Next` |

## Release notes

Write Japanese first, then `---`, then English, and present the same content and conditions in a courteous tone using short paragraphs and lists.
Describe what changes for people who use the library, in terms they can understand, instead of explaining it in implementation terms.

### Sections

Follow the table from top to bottom and omit sections marked “when applicable” if there is nothing to include.

| Section | Include | Source |
| --- | --- | --- |
| One opening sentence | The version and the biggest change | — |
| Before updating (when applicable) | How callers must adapt to a public API change, how to migrate saved records, or a higher minimum Rust version | Compatibility changes |
| Security (when applicable) | Fixed vulnerabilities and their impact, including dependency updates that address a CVE | `fix`, `build` |
| New features (when applicable) | What users can now do | `feat` |
| Improvements (when applicable) | Changes in speed, memory use, or typesetting results | `perf`, behavior-changing `feat` |
| Bug fixes (when applicable) | See “Writing about bug fixes” | `fix` |
| Known issues (when applicable) | Remaining bugs and workarounds | — |
| Link to all changes | See “Checking the notes against commits and adding links” | — |

### What to write under “Before updating” for 0.2.0

This list covers only the changes to how a book is opened, to `BookSession`, to fonts and to `PaginationCache`, so collect the other changes separately, and remove this section once 0.2.0 is published.

- `Engine::open_book`, `open_bytes` and `open_book_with_options` moved to the root functions `open` and `open_bytes` and to `OpenOptions::open` and `OpenOptions::open_bytes`.
- `formats::parse_*`, `formats::open_bytes`, `formats::open_with_options`, `formats::open_epub_bytes` and `formats::MarkupKind` are now private, and the ways to open a book from a file or from bytes are the root `open` and `open_bytes` and the methods of `OpenOptions`.
- Where you used `formats::parse_html_book`, use `Book::from_html`.
- `Limits`, `EngineBuilder::limits`, `Engine::limits`, `Engine::cached_chapter_count` and `Engine::clear_layout_cache` are gone, and because the chapter cache is gone, nothing replaces `with_max_cached_chapters` and `with_max_cached_pages`.
- You lower the size limit of a single-file book with `OpenOptions::max_text_bytes`.
- Typesetting such as `Engine::layout` moved to the methods of the `BookSession` that `Engine::session` makes, no longer takes the book as an argument, and returns a `Layout` or a `PageLayout`.
- You take the typeset pages from `Layout::pages` and `PageLayout::page`, and `fixed_layout_single_page_typeset` returns a `PageLayout`, and a page number past the fixed pages or an empty viewport is an `ErrorKind::InvalidInput` error.
- `Engine::take_layout_warnings` is gone, and you receive the warnings in `Layout::warnings` and `PageLayout::warnings`.
- `LayoutWarningKind::LimitReached` is now `LimitReached(Limit)`, which holds the limit that was reached in a `Limit`.
- `EngineStats::embedded_fonts` is split into `user_fonts` and `book_fonts`, and the fields about the chapter cache are gone.
- `from_pages` of `PaginationCache` is gone: make a cache with `from_pagination` when you have the `Pagination` of the whole book, or `push` chapter by chapter into a `builder`.
- `matches` is gone, and `check`, which takes the book, the settings and the font environment key, says which of them differs with `CacheError::Stale`.
- The fields of `PaginationCache` and the `CachedPage` type are not public, so read the number of pages and their ranges with `page_count` and `page_range`.
- `cache::settings_cache_key` is replaced by `LayoutSettings::pagination_key`, which does not include the colours, and `cache::book_cache_key` is not public.
- Above 200,000 pages, making a cache and reading one return `CacheError::TooManyPages` instead of cutting the rest off.
- The saved form is version 12, and records of version 11 and earlier are not read.

### Writing about bug fixes

- Use the user's terms to describe the conditions and symptoms, and record the internal cause in the commit message.
- Say when a bug occurred only with a specific format or a particular way a book is built.
- Always list data-related bugs, such as lost saved records or records that point to the wrong place, first, and include anything callers need to do, such as checking their data or reconfiguring settings.
- Omit bugs introduced and fixed within the same release, and user-invisible changes such as `fix(ci)` and `test`.
- Write one item per symptom, grouping commits that fixed the same symptom and separating different symptoms fixed by a single commit.
- Link to the issue if there is one.

### Dependency updates

- Cover only the dependency updates that reach the users of the library, such as dependencies that appear in the public API's types and updates that raise the minimum Rust version, and omit tools used only in workflows, such as GitHub Actions.
- Describe updates that include security fixes, such as CVEs, under “Security.”
- When an update changes typesetting results or the formats the library opens, describe the change under “Improvements” or “Bug fixes.”
- Omit other dependency updates.

### Checking the notes against commits and adding links

- Before writing the notes, list every commit since the previous tag in a table using `git log vPrev..HEAD`.
- For each commit, record where it appears in the notes or why you omitted it, such as CI-only changes, a bug introduced and fixed in the same release, or a change users cannot see, and keep the table with the draft notes outside the repository.
- Pin each link to a document or file to the appropriate tag (for example, `blob/vX.Y.Z/…`).
- End both language versions with a link comparing the last and current versions, using equivalent forms such as `**[0.1.0 からの全変更](…/compare/v0.1.0...v0.1.1)**` and `**[All changes since 0.1.0](…/compare/v0.1.0...v0.1.1)**`.
- Follow “English documentation” below when writing the English notes.

## English documentation

Apply these steps to the English release notes and English documentation, including `README.en.md`, `docs/en/`, and English paragraphs in `CONTRIBUTING.md`.

1. Write the English version once the Japanese is settled, matching its sections, items, and conditions without adding material.
2. When the Japanese changes, update the English in the same commit and PR.
3. Have a reader with no prior context (such as Sonnet or Qwen) compare the conditions, numbers, versions, links, and steps across languages, then correct any discrepancies. Keep the comparison results outside the repository.

## Dependabot PRs

- Every Monday at 09:00 JST, Dependabot opens one PR per kind of dependency listed in `.github/dependabot.yml` (Cargo and GitHub Actions) that groups the minor and patch updates, and proposes only versions that have been published for 7 days.
- Once `CI success` passes, the auto-merge enabled by `dependabot-auto-merge.yml` brings the PR into `main` as a merge commit.
- While the repository is private, GitHub's limits leave branch protection and auto-merge unavailable, so `dependabot-auto-merge.yml` does not run. Until then, a person checks `CI success` and merges the PR.
- The merge commit's subject is the PR title (the English `build(deps): …` that Dependabot writes) and its body is empty.
- Dependabot's commits and the auto-merge commits are exceptions to the Japanese subject rule and the tsuzuri rule in “Commit messages.”
- Write the commits that a person adds to a Dependabot branch under the same rules as any other commit.
- A PR whose CI fails is not merged automatically, and a person investigates the cause.
- Updates that need review, such as major updates, arrive as one PR per kind of dependency, in a group whose name ends with `-review`, and are not merged automatically.
- Read the changelogs and breaking changes, use the `available` list from `cargo update --dry-run` too, apply the updates one at a time on a work branch, and close the PR when you are done.
- Opening a PR per update would run the whole CI each time, so the updates are grouped per kind of dependency.
- If an update includes a security fix, increment Z and release it without waiting.
- An auto-merge commit is created with the workflow's token, so CI does not run automatically on `main` after the merge (a GitHub limitation); the PR's CI has already checked it, and the CI that runs on the push of the release merge commit covers everything again.
- Also list Dependabot's commits and the merge commits in the reconciliation table for the release notes, and follow “Dependency updates” under “Release notes” to decide whether to write about them.

## Where the rules live

- Keep the main guide in `docs/RELEASING.md` and the English version in `docs/en/RELEASING.md`.
- In `AGENTS.md`, direct agents to read the guide before working on a release, commit messages, or release notes.
- Keep a summary and links to the guide in the “Releases” section of `CONTRIBUTING.md`.
- The sections on commit messages, the co-author table, Dependabot PRs, and English documentation follow the same approach as `docs/RELEASING.md` of Hayate Reader and Hayate Library, so when you change one of them, review the other.
- Draft the release notes outside the repository and post them from there.
