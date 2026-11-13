/* Upstream SQLite 3.46.1 (amalgamation) executed as a TigerOS guest process:
 * schema creation, a committed transaction, a rollback, reopening the same
 * database file, integrity_check, and a second connection contending for the
 * write lock. */
// tiger-stack: 512
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "sqlite3.h"
#include "rt.h"

static int count_rows(sqlite3 *db)
{
    sqlite3_stmt *statement = NULL;
    int count = -1;
    if (sqlite3_prepare_v2(db, "SELECT count(*) FROM items", -1, &statement, NULL) == SQLITE_OK &&
        sqlite3_step(statement) == SQLITE_ROW) {
        count = sqlite3_column_int(statement, 0);
    }
    sqlite3_finalize(statement);
    return count;
}

int main(void)
{
    const char *path = "/tmp/rt-sqlite.db";
    unlink(path);
    sqlite3 *db = NULL;
    int opened = sqlite3_open(path, &db) == SQLITE_OK;
    rt_check("sqlite-open", opened);
    if (!opened) {
        return rt_finish("rt-sqlite");
    }

    char *error = NULL;
    int created = sqlite3_exec(db, "CREATE TABLE items(id INTEGER PRIMARY KEY, name TEXT NOT NULL, value INTEGER);",
                               NULL, NULL, &error) == SQLITE_OK;
    sqlite3_free(error);
    rt_check("sqlite-create-table", created);

    int inserted = sqlite3_exec(db, "BEGIN;"
                                    "INSERT INTO items(name,value) VALUES('alpha',10);"
                                    "INSERT INTO items(name,value) VALUES('beta',20);"
                                    "INSERT INTO items(name,value) VALUES('gamma',30);"
                                    "COMMIT;",
                                NULL, NULL, &error) == SQLITE_OK;
    sqlite3_free(error);
    rt_check("sqlite-insert-commit", inserted);

    sqlite3_stmt *sum = NULL;
    int total = -1;
    if (sqlite3_prepare_v2(db, "SELECT sum(value) FROM items", -1, &sum, NULL) == SQLITE_OK &&
        sqlite3_step(sum) == SQLITE_ROW) {
        total = sqlite3_column_int(sum, 0);
    }
    sqlite3_finalize(sum);
    rt_check("sqlite-query-in-transaction", total == 60 && count_rows(db) == 3);

    int rolled_back = sqlite3_exec(db, "BEGIN; INSERT INTO items(name,value) VALUES('discard',99); ROLLBACK;", NULL, NULL,
                                   &error) == SQLITE_OK;
    sqlite3_free(error);
    rt_check("sqlite-rollback", rolled_back && count_rows(db) == 3);

    int integrity = 0;
    sqlite3_stmt *check = NULL;
    if (sqlite3_prepare_v2(db, "PRAGMA integrity_check", -1, &check, NULL) == SQLITE_OK &&
        sqlite3_step(check) == SQLITE_ROW) {
        integrity = strcmp((const char *)sqlite3_column_text(check, 0), "ok") == 0;
    }
    sqlite3_finalize(check);
    rt_check("sqlite-integrity-check", integrity);

    /* A second connection must not get the write lock while the first holds it. */
    sqlite3 *other = NULL;
    int second_open = sqlite3_open(path, &other) == SQLITE_OK;
    sqlite3_busy_timeout(other, 0);
    int busy = 0;
    if (second_open && sqlite3_exec(db, "BEGIN IMMEDIATE", NULL, NULL, NULL) == SQLITE_OK) {
        busy = sqlite3_exec(other, "BEGIN IMMEDIATE; INSERT INTO items(name,value) VALUES('other',1); COMMIT;", NULL, NULL,
                            NULL) == SQLITE_BUSY;
        sqlite3_exec(db, "COMMIT", NULL, NULL, NULL);
    }
    rt_check("sqlite-write-lock-contention", second_open && busy);
    if (other) {
        sqlite3_close(other);
    }
    sqlite3_close(db);

    /* Reopen after close: the committed rows are still there. */
    sqlite3 *reopened = NULL;
    int durable = sqlite3_open(path, &reopened) == SQLITE_OK && count_rows(reopened) == 3;
    rt_check("sqlite-reopen-sees-committed-rows", durable);
    if (reopened) {
        sqlite3_close(reopened);
    }
    struct stat info;
    rt_check("sqlite-database-file-persisted", stat(path, &info) == 0 && info.st_size > 0);

    unlink(path);
    return rt_finish("rt-sqlite");
}
