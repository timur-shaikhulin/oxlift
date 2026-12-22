# oxlift.dev

The website: one static page. In this folder:

```sh
python3 build.py && python3 -m http.server -d dist
```

- `page.html` is the page. Its `{{names}}` are filled by `build.py` from
  [ox-sqlite's status report](https://github.com/timur-shaikhulin/ox-sqlite/blob/main/reports/status.json):
  speed, platforms, SQLite's version and rusqlite's test counts. Do not write those numbers by hand.
- Three figures are not in that report and are written in `page.html`: sqllogictest's queries,
  fuzzcheck's cases (oxlift's README) and the planted bugs (ox-sqlite-qa, `reports/oracle-strength.md`).
- `data/samples.json` holds the side-by-side samples, copied from oxlift's examples and ox-sqlite by
  `python3 update_samples.py ../.. OX_SQLITE_CHECKOUT SQLITE3_C`. Run it after a new translation; it says which samples changed.
- After the first release on crates.io, set `ON_CRATES_IO = True` in `build.py`.
- `.github/workflows/pages.yml` publishes it when it changes on `master` and once a day.
  The build stops, and the site stays as it was, if a check of ox-sqlite does not pass.

Fonts: IBM Plex Sans and IBM Plex Mono, SIL Open Font License (`static/fonts/OFL.txt`).
