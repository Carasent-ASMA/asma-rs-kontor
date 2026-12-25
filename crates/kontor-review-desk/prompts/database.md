Your subject is the database and stored data. Find out whether this change can lose data, make it wrong or stop the service.

- Does the migration work on the data that exists today, including empty and duplicate values? Can it run twice, or stop halfway?
- Does the version that is running now still work while and after the migration runs?
- Can it lock a large table, or read all of it, during normal use?
- Are writes that belong together saved together? What happens with two users at the same time?
- Do queries, joins and filters return the right rows, for one customer only, including rows with empty values?
- Do access rules, views, triggers and generated types still match the table?
