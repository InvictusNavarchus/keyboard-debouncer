# Agent instructions

## Querying the tracker database

`/var/lib/keyboard-debouncer/keys.db` records every key press in order, so it is
effectively a keylog and can contain passwords. Only the `kbd-debouncer` service
user and root can read it. Keep it that way: do not loosen its permissions, add
accounts to its group, or copy the raw database elsewhere.

Anything you read from it also ends up in your transcript. Select only aggregates,
such as daily counts per key. Never output individual events, their order, or their
exact times. If a question needs raw events, ask the user first.

`sudo` cannot prompt for a password without a terminal. On a desktop session, run
the query yourself through `pkexec`, which opens a graphical password prompt:

```bash
pkexec --user kbd-debouncer --keep-cwd \
  /usr/bin/sqlite3 -safe -readonly /var/lib/keyboard-debouncer/keys.db \
  < query.sql > result.csv
```

Keep every flag:

- `--user kbd-debouncer` reads the database without root.
- `--keep-cwd` is required because that account has no home directory for `pkexec`
  to start in.
- `-safe` stops the SQL file from running shell commands or opening other files.
  `-readonly` alone does not.

Before running it:

- Test the SQL on a small synthetic database. See
  [the recorded data](docs/health-tracking.md#recorded-events-and-timing) for the schema.
- Tell the user that a prompt is coming and what the query exports. Each call prompts
  again, so export once and analyze the result file.
- Allow a long command timeout. The user has to answer the prompt, and a full-history
  query can take minutes over millions of rows.

If the prompt is dismissed or fails, or no graphical session is available, stop and
give the user the command to run. Do not retry or switch to another way of gaining
access.
