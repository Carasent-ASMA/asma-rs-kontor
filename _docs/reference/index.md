# Kontor reference

Select the reference for the desk, seat or review behavior you need to understand.
[All documentation](../index.md)

| Document | Summary | Status | When to Load |
| --- | --- | --- | --- |
| [Recommended teams and seats](2026-09-04-23-35-reference-recommended-teams-and-seats.md) | Role responsibilities, fleet-design recommendations and explicit implementation limits | Recommendation; implementation limits re-checked at `0971674d` | Designing teams or evaluating models for roles |
| [Durable desks in kontord](2026-10-10-23-55-reference-kontord-durable-desks.md) | ASMA-8450: epic-independent `DESK • ADAM` / `DESK • PR REVIEW` projects, their supported operations and limits, explicit successor selection and rollback | Merged (PR #295, `733807cc`); atomic fresh ensure and refusal exits in PR #299 (`813135fd`), desk-directory seat MCP in PR #300 (`0971674d`) | Ensuring, materializing or reading back a desk; selecting or rolling back a desk-capable Team Definition |
| [Durable desk seats in kontord](2026-10-11-02-20-reference-kontord-durable-desk-seats.md) | ASMA-8451: dated `paseo_direct` / `daemon` seat declarations (`LSA • GENERAL`), the seat report, missing-only reconciliation with its replay fence, support limits and the operator runbook | Merged (PR #296, `430975a3`) | Declaring a desk seat; reading or reconciling a desk's seats; deciding whether Kontor may restart one |
| [Desk Adams in kontord](2026-10-11-05-36-reference-kontord-desk-adams.md) | ASMA-8452: epic and ad-hoc Adam subjects in the `ADAM` desk workspace, role-led titles, cross-vendor LSA→TPM handoff, ad-hoc origin binding on `epics:apply`, desk-project placement with no epic label, no-ECP delivery and the support limits | Merged (PR #297, `b3db4adf`) | Placing, handing off or binding a desk Adam; declaring `desk_leadership` |
| [PR reviews in kontord](2026-10-11-11-35-reference-kontord-pr-reviews.md) | ASMA-8453: one Adam tab (`TPM • <key> • <repo>#<n>`) and one review room (`RSW • …`, `REV A` / `REV B` / `JUDGE`) per pull request on the PR desk, identified by repository and number and authorized by the confirmed Jira key's publication binding; open, close with desk and sibling isolation, readback, and the support limits | Merged (PR #298, `e376f405`) | Opening, closing or reading a PR review; declaring `pr_review` |
