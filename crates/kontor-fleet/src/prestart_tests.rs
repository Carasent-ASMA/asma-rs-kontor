use super::*;

const POLICY_BYTES: &[u8] = b"synthetic prestart policy";

fn rung(account: &str, model: &str) -> ModelRung {
    ModelRung {
        provider: ProviderRef(account.to_owned()),
        model: ModelRef(model.to_owned()),
        effort: None,
    }
}

fn route(step: u16, sub_step: u16, account: &str, model: &str, vendor: &str) -> FleetRoute {
    FleetRoute {
        rung: rung(account, model),
        step,
        sub_step,
        vendor: vendor.to_owned(),
    }
}

fn resolution() -> FleetResolution {
    FleetResolution {
        provenance: FleetProvenance {
            policy_hash: ContentHash::of(POLICY_BYTES),
            schema_version: 1,
            binding_key: "seat-key".to_owned(),
            chain: "chain-one".to_owned(),
        },
        routes: vec![
            route(1, 1, "account-a", "model-one", "vendor-x"),
            route(1, 2, "account-b", "model-one", "vendor-x"),
            route(2, 1, "account-a", "model-two", "vendor-y"),
        ],
        excluded: vec![PolicyExclusion {
            step: 3,
            model: "model-three".to_owned(),
            account: None,
            reason: ExclusionReason::NoVision,
        }],
    }
}

fn instant() -> Timestamp {
    Timestamp::UNIX_EPOCH
}

fn observation(account: &str, model: &str) -> RouteObservation {
    RouteObservation {
        account: account.to_owned(),
        model: model.to_owned(),
        effort: None,
        mode: None,
        state: RouteHealthState::Available,
        observed_at: instant(),
        revision: "evidence-1".to_owned(),
    }
}

fn observed(observations: Vec<RouteObservation>) -> RouteHealth {
    RouteHealth {
        as_of: instant(),
        max_age_seconds: 60,
        mode: None,
        observations,
    }
}

fn position(selection: &FleetSelection) -> Option<(u16, u16, &str)> {
    selection
        .selected
        .as_ref()
        .map(|route| (route.step, route.sub_step, route.rung.provider.0.as_str()))
}

fn reasons(selection: &FleetSelection) -> Vec<Option<ExclusionReason>> {
    selection
        .considered
        .iter()
        .map(|considered| considered.excluded)
        .collect()
}

fn assert_complete(resolution: &FleetResolution, selection: &FleetSelection) {
    let routes: Vec<&FleetRoute> = selection
        .considered
        .iter()
        .map(|considered| &considered.route)
        .collect();
    assert_eq!(routes, resolution.routes.iter().collect::<Vec<_>>());
    assert_eq!(selection.provenance, resolution.provenance);
    assert_eq!(selection.excluded_by_policy, resolution.excluded);
}

#[test]
fn guard_moves_selection_to_the_second_account_on_step_one() {
    let resolution = resolution();
    let mut seen = Vec::new();
    let selection = resolution.select_with_guard(&Eligibility::default(), None, |route| {
        seen.push((route.step, route.sub_step));
        if route.rung.provider.0 == "account-a" {
            Err(ExclusionReason::AccountUnavailableNow)
        } else {
            Ok(())
        }
    });
    assert_eq!(position(&selection), Some((1, 2, "account-b")));
    assert!(selection.selected_validity.is_none());
    assert_eq!(
        reasons(&selection),
        [
            Some(ExclusionReason::AccountUnavailableNow),
            None,
            Some(ExclusionReason::AccountUnavailableNow),
        ]
    );
    assert_eq!(seen, [(1, 1), (1, 2), (2, 1)]);
    assert_complete(&resolution, &selection);
}

#[test]
fn guard_falls_back_to_step_two_when_it_rejects_all_of_step_one() {
    let resolution = resolution();
    let selection = resolution.select_with_guard(&Eligibility::default(), None, |route| {
        if route.step == 1 {
            Err(ExclusionReason::RouteUnavailableNow)
        } else {
            Ok(())
        }
    });
    assert_eq!(position(&selection), Some((2, 1, "account-a")));
    assert_eq!(
        reasons(&selection),
        [
            Some(ExclusionReason::RouteUnavailableNow),
            Some(ExclusionReason::RouteUnavailableNow),
            None,
        ]
    );
    assert_complete(&resolution, &selection);
}

#[test]
fn guard_that_rejects_every_route_selects_nothing_even_when_health_admits_all() {
    let resolution = resolution();
    let health = observed(vec![
        observation("account-a", "model-one"),
        observation("account-b", "model-one"),
        observation("account-a", "model-two"),
    ]);
    let selection = resolution.select_with_guard(&Eligibility::default(), Some(&health), |_| {
        Err(ExclusionReason::RouteUnavailableNow)
    });
    assert_eq!(selection.selected, None);
    assert!(selection.selected_validity.is_none());
    assert_eq!(
        reasons(&selection),
        [Some(ExclusionReason::RouteUnavailableNow); 3]
    );
    assert_eq!(selection.route_health.as_ref(), Some(&health));
    assert_complete(&resolution, &selection);
}

#[test]
fn hard_exclusions_precede_the_guard_and_cannot_be_readmitted() {
    let resolution = resolution();
    let health = observed(vec![
        observation("account-a", "model-one"),
        observation("account-b", "model-one"),
        observation("account-a", "model-two"),
    ]);
    let eligibility = Eligibility {
        unavailable_accounts: BTreeSet::from(["account-a".to_owned()]),
        excluded_vendors: BTreeSet::from(["vendor-x".to_owned()]),
    };
    let mut seen = Vec::new();
    let selection = resolution.select_with_guard(&eligibility, Some(&health), |route| {
        seen.push((route.step, route.sub_step));
        Ok(())
    });
    assert_eq!(selection.selected, None);
    assert!(selection.selected_validity.is_none());
    assert_eq!(
        reasons(&selection),
        [
            Some(ExclusionReason::AccountUnavailableNow),
            Some(ExclusionReason::VendorExcluded),
            Some(ExclusionReason::AccountUnavailableNow),
        ]
    );
    assert!(seen.is_empty());
    assert_eq!(selection.eligibility, eligibility);
    assert_complete(&resolution, &selection);
}

#[test]
fn guard_runs_before_health_and_health_still_applies_after_it() {
    let resolution = resolution();
    let health = observed(vec![observation("account-a", "model-two")]);
    let selection = resolution.select_with_guard(&Eligibility::default(), Some(&health), |route| {
        if (route.step, route.sub_step) == (1, 1) {
            Err(ExclusionReason::RouteUnavailableNow)
        } else {
            Ok(())
        }
    });
    assert_eq!(position(&selection), Some((2, 1, "account-a")));
    assert!(selection.selected_validity.is_some());
    assert_eq!(
        reasons(&selection),
        [
            Some(ExclusionReason::RouteUnavailableNow),
            Some(ExclusionReason::RouteUnobserved),
            None,
        ]
    );
    assert_eq!(selection.route_health.as_ref(), Some(&health));
    assert_complete(&resolution, &selection);
}

#[test]
fn repeated_evidence_stays_unknown_and_repeated_selection_is_equal() {
    let resolution = resolution();
    let health = observed(vec![
        observation("account-a", "model-one"),
        observation("account-a", "model-one"),
        observation("account-b", "model-one"),
    ]);
    let first = resolution.select_with_guard(&Eligibility::default(), Some(&health), |_| Ok(()));
    let second = resolution.select_with_guard(&Eligibility::default(), Some(&health), |_| Ok(()));
    assert_eq!(position(&first), Some((1, 2, "account-b")));
    assert_eq!(
        reasons(&first),
        [
            Some(ExclusionReason::RouteHealthUnknown),
            None,
            Some(ExclusionReason::RouteUnobserved),
        ]
    );
    assert_eq!(first, second);
}

#[test]
fn legacy_selection_is_unchanged_and_equals_a_guard_that_admits_everything() {
    let resolution = resolution();
    let health = observed(vec![observation("account-b", "model-one")]);
    let eligibilities = [
        Eligibility::default(),
        Eligibility {
            unavailable_accounts: BTreeSet::from(["account-b".to_owned()]),
            excluded_vendors: BTreeSet::new(),
        },
        Eligibility {
            unavailable_accounts: BTreeSet::new(),
            excluded_vendors: BTreeSet::from(["vendor-x".to_owned()]),
        },
    ];
    for eligibility in &eligibilities {
        for stated in [None, Some(&health)] {
            assert_eq!(
                resolution.select_observed(eligibility, stated),
                resolution.select_with_guard(eligibility, stated, |_| Ok(()))
            );
        }
        assert_eq!(
            resolution.select(eligibility),
            resolution.select_observed(eligibility, None)
        );
    }
    let legacy = resolution.select_observed(&Eligibility::default(), Some(&health));
    assert_eq!(position(&legacy), Some((1, 2, "account-b")));
    assert!(legacy.selected_validity.is_some());
    assert_eq!(
        reasons(&legacy),
        [
            Some(ExclusionReason::RouteUnobserved),
            None,
            Some(ExclusionReason::RouteUnobserved),
        ]
    );
    assert_eq!(legacy.route_health.as_ref(), Some(&health));
    assert_eq!(legacy.eligibility, Eligibility::default());
    assert_complete(&resolution, &legacy);
    let negative_only = resolution.select_observed(&Eligibility::default(), None);
    assert_eq!(position(&negative_only), Some((1, 1, "account-a")));
    assert!(negative_only.selected_validity.is_none());
    assert_eq!(negative_only.route_health, None);
    assert_eq!(reasons(&negative_only), [None, None, None]);
}
