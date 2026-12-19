use super::annotate::State;
use super::schema::Condition;
use super::Item;
use super::PreviewOptions;
use super::View;

fn displayed(view: &View<'_>, item: &Item, target: &str) -> bool {
    item.legs().any(|l| l.value.account == target)
        || (item.members.len() == 1
            && view
                .rendered
                .hints
                .accounts
                .iter()
                .any(|hint| hint.field_index.is_some() && hint.address.as_deref() == Some(target)))
}

fn effects(views: &[View<'_>], items: &[Item], state: &State, i: usize, target: &str) -> bool {
    let Some(flow) = views[i].decoded.node.flow.as_ref() else {
        return false;
    };
    let visible = || {
        items
            .iter()
            .enumerate()
            .filter(|(j, item)| *j != i && !item.consumed && !item.hidden)
    };
    let represented = visible().any(|(j, item)| displayed(&views[j], item, target));
    if items[i]
        .inputs
        .iter()
        .any(|leg| leg.value.account == target && leg.value.amount != Some(0))
    {
        return false;
    }
    for leg in items[i].legs().filter(|l| l.value.account == target) {
        let covers = |other: &super::Leg| {
            other.value.account == target
                && other.value.amount == leg.value.amount
                && leg.agrees(other)
                && other.value.value_kind == leg.value.value_kind
        };
        if leg.symbolic()
            || !visible().any(|(_, item)| {
                if leg.value.amount == Some(0) {
                    item.legs().any(covers)
                } else {
                    item.members.iter().all(|index| *index > i) && item.inputs.iter().any(covers)
                }
            })
        {
            return false;
        }
    }
    let mut scoped = false;
    for reset in flow
        .account_resets
        .iter()
        .filter(|r| views[i].account(&r.account) == Some(target))
    {
        let Some(entry) = state.safe.iter().find(|s| {
            s.declarer == i && s.domain.account == target && s.domain.kind == reset.value_kind
        }) else {
            return false;
        };
        let covered = visible().any(|(j, item)| {
            let in_domain = item
                .legs()
                .any(|l| l.domain().as_ref() == Some(&entry.domain));
            if entry.scope.is_none() {
                return in_domain;
            }
            item.members
                .iter()
                .any(|m| *m > i && entry.admits(views, *m))
                && (in_domain || views[j].uses(target))
        });
        if !covered {
            return false;
        }
        scoped |= entry.scope.is_some();
    }
    if let Some(m) = flow
        .mint_association
        .as_ref()
        .filter(|m| views[i].account(&m.account) == Some(target))
    {
        let mint = views[i].account(&m.mint);
        if mint.is_none()
            || !visible().any(|(_, item)| {
                item.legs()
                    .any(|l| l.value.account == target && l.value.mint.as_deref() == mint)
            })
        {
            return false;
        }
    }
    if let Some(o) = flow
        .owner_association
        .as_ref()
        .filter(|o| views[i].account(&o.account) == Some(target))
    {
        let Some(owner) = views[i].address(&o.owner) else {
            return false;
        };
        // Showing only the token account is not proof of its owner. Require
        // an equivalent, visible association for the same two public keys.
        if !visible().any(|(j, item)| {
            let view = &views[j];
            item.members.len() == 1
                && view
                    .decoded
                    .node
                    .flow
                    .as_ref()
                    .and_then(|f| f.owner_association.as_ref())
                    .is_some_and(|other| {
                        view.account(&other.account) == Some(target)
                            && view.address(&other.owner) == Some(owner)
                    })
                && displayed(view, item, target)
                && view
                    .rendered
                    .canonical
                    .fields
                    .iter()
                    .any(|f| f.value == owner)
        }) {
            return false;
        }
    }
    represented || scoped
}

fn matches(
    views: &[View<'_>],
    items: &[Item],
    state: &State,
    options: &PreviewOptions,
    i: usize,
) -> bool {
    let view = &views[i];
    let Some(hide) = view
        .decoded
        .node
        .flow
        .as_ref()
        .and_then(|f| f.hide_conditions.as_ref())
    else {
        return false;
    };
    hide.sets().any(|set| {
        set.iter().all(|rule| {
            let Some(target) = view.address(&rule.target) else {
                return false;
            };
            match rule.condition {
                Condition::IsSigner => options.signer.as_deref() == Some(target),
                Condition::IsAnotherSigner => {
                    options.signer.as_deref().is_some_and(|s| s != target)
                        && views.iter().any(|v| {
                            v.input.fee_payer == Some(target)
                                || v.input
                                    .accounts
                                    .iter()
                                    .any(|a| a.is_signer && a.pubkey == target)
                        })
                }
                Condition::CreatedInTransaction => {
                    state.created.get(target).is_some_and(|at| *at < i)
                }
                Condition::AccountUsedElsewhere => views
                    .iter()
                    .enumerate()
                    .any(|(j, v)| i != j && v.uses(target)),
                Condition::AccountEffectsDisplayedElsewhere => {
                    effects(views, items, state, i, target)
                }
            }
        })
    })
}

pub(super) fn apply(
    views: &[View<'_>],
    items: &mut [Item],
    state: &State,
    options: &PreviewOptions,
) {
    for (view, item) in views.iter().zip(items.iter_mut()) {
        // Only a descriptor opting into value flow may request removal.
        let node = view.decoded.node;
        item.hidden = !item.consumed
            && !item.pinned
            && node.flow.is_some()
            && item.legs().next().is_none()
            && node
                .display
                .as_ref()
                .and_then(|d| d.intent.as_deref())
                .is_none_or(|s| s.trim().is_empty());
    }
    let mut by_rules = Vec::new();
    for i in 0..items.len() {
        let item = &items[i];
        if !item.hidden
            && !item.consumed
            && !item.pinned
            && item.members.len() == 1
            && matches(views, items, state, options, i)
        {
            items[i].hidden = true;
            by_rules.push(i);
        }
    }
    // A witness that was visible on the forward pass might itself have
    // disappeared. Re-evaluate the whole OR of ANDs, only retracting hides.
    for i in by_rules.into_iter().rev() {
        items[i].hidden = matches(views, items, state, options, i);
    }
}
