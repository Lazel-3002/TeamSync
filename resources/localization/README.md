# TeamSync localization terminology

`teamsync-ui-terminology.tsv.gz` is a compact, UTF-8 reference glossary for
TeamSync's recurring interface terms. It is deliberately a **terminology
reference**, not a machine-translation dictionary and not a runtime fallback.
A spelling dictionary can validate a word but cannot produce a natural,
context-aware UI translation.

The glossary contains the source text in its first column and reviewed target
terms for the languages currently being researched. It is kept compressed to
avoid adding a large payload to the application package. Before a new locale is
made selectable, every user-visible string must have a reviewed translation in
that locale's complete UI catalogue and pass the no-fallback UI test.

The entries are original short terminology selections. They are not copied from
third-party dictionaries. External sources are consulted only to verify common
product terminology; their text and word lists are not bundled.

## Catalogues

`catalogs/` contains one JSON catalogue per supported locale (`meta.json`
`supported`), each with a `structured` table (keys used by `t("…")` and the
`data-i18n*` attributes) and a `legacy` table (Turkish text baked into dynamic
markup → its translation). The English source tables are `base-strings.json`
(structured keys), `legacy-en.json` (legacy terms) and `extra-strings.json`
(shell/teams strings). All of them are compiled into the app (`crates/ui/src/i18n.rs`).

```
cargo xtask i18n-audit          # human-readable report
cargo xtask i18n-audit --json   # full report incl. missing keys
```

The audit fails (exit code 2) while any catalogue misses a structured key or a
legacy term, a supported locale has no catalogue, or the UI uses a key
(`t("…")`, `tv("…")`, `data-i18n*="…"` in `crates/ui` and `web/*.html`) that
does not exist in English.

Adding a UI string: add the English text to `base-strings.json` (`en`, plus
`tr`), add the key to every catalogue, then run the audit.
`tools/i18n/seed_machine_draft.py` can fill empty catalogue entries with a
machine draft for review; it is never used at runtime.
