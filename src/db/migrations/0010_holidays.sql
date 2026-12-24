-- Team-wide holidays, dates inclusive. Never pruned: /team performance
-- reads them for past periods.
CREATE TABLE holidays (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    name       TEXT NOT NULL,
    start_date TEXT NOT NULL,
    end_date   TEXT NOT NULL
);
