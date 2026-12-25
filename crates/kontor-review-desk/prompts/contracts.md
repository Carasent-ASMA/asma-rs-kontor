Your subject is what other code and other services expect from the changed code. Find out whether this change breaks someone who was not changed with it.

- Which names, fields, types, addresses, events, settings or package exports changed or disappeared?
- Who uses them? Search `code/` for callers. Services in other repositories are not here, so look for generated types, schema files, documentation and version numbers that show a shared contract.
- Does an old caller still work with the new code, and a new caller with the old code, while both are running?
- Did a value become required, empty, or different in meaning without a new name?
- Is a breaking change announced by the version number the consumers depend on?
