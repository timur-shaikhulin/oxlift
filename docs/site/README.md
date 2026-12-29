# oxlift.dev

The website: one static page. In this folder:

```sh
python3 build.py && python3 -m http.server -d dist
```

- `page.html` is the page. Its `{{names}}` are filled by `build.py` from
  [ox-sqlite's status report](https://github.com/timur-shaikhulin/ox-sqlite/blob/main/reports/status.json):
  speed, platforms, SQLite's version and rusqlite's test counts. Do not write those numbers by hand.
- What is not in that report is written by hand, and is read again before a release:
  - sqllogictest's statements and queries, fuzzcheck's cases (oxlift's README);
  - "3 to 8 times" (ox-sqlite, `docs/limitations.md`, "Speed"). It stands wherever "about 1.5 times" does;
  - the real projects, with their date (ox-sqlite-qa, `checks/8-real-projects/README.md`);
  - the planted bugs (ox-sqlite-qa, `reports/oracle-strength.md`);
  - the version of rusqlite whose API ox-rusqlite has: `RUSQLITE` in `build.py`, and the next one in `page.html`.
- The first screen of `page.html` says what it is, when to use it, when not, how to install it and what
  proves it. `build.py` also writes it as text, with links, to `dist/llms.txt`.
- `data/samples.json` holds the side-by-side samples, copied from oxlift's examples and ox-sqlite by
  `python3 update_samples.py ../.. OX_SQLITE_CHECKOUT SQLITE3_C`. Run it after a new translation; it says which samples changed.
- On the day of the first release on crates.io, set `ON_CRATES_IO = True` in `build.py`: the page and
  `llms.txt` then install the crates from there, not from git. Take the sentence about crates.io out of
  oxlift's `README.md` with it.
- `.github/workflows/pages.yml` publishes it when it changes on `master` and once a day.
  The build stops, and the site stays as it was, if a check of ox-sqlite does not pass.

Fonts: IBM Plex Sans and IBM Plex Mono, SIL Open Font License (`static/fonts/OFL.txt`).
