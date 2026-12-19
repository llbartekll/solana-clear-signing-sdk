//! Left-to-right sRFC 41 scan. No backtracking across an unrelated write.
use super::annotate::Safe;
use super::annotate::State;
use super::Item;
use super::Leg;
use super::View;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rule {
    Numeric,
    Symbolic,
}

fn junction(a: &Item, b: &Item) -> Option<Rule> {
    if a.excluded
        || b.excluded
        || a.pinned
        || b.pinned
        || a.outputs.is_empty()
        || a.outputs.len() != b.inputs.len()
    {
        return None;
    }
    let mut rule = None;
    for (out, input) in a.outputs.iter().zip(&b.inputs) {
        if out.value.account != input.value.account || !out.agrees(input) {
            return None;
        }
        let pair = match (out.value.amount, input.value.amount) {
            (Some(x), Some(y)) if x == y => Rule::Numeric,
            (Some(_), Some(_)) => return None,
            _ => Rule::Symbolic,
        };
        if rule.replace(pair).is_some_and(|previous| previous != pair) {
            return None;
        }
    }
    rule
}

fn transformer(item: &Item) -> bool {
    item.inputs.len() != item.outputs.len()
        || item
            .inputs
            .iter()
            .zip(&item.outputs)
            .any(|(a, b)| a.value.value_kind != b.value.value_kind || !a.agrees(b))
}

fn keep_first(a: &Item, b: &Item) -> bool {
    match (transformer(a), transformer(b)) {
        (true, false) if a.inputs.len() != a.outputs.len() || !a.legs().all(Leg::symbolic) => true,
        (false, true) if b.inputs.len() != b.outputs.len() || !b.legs().all(Leg::symbolic) => false,
        _ => {
            b.inputs.iter().filter(|l| l.symbolic()).count()
                > a.outputs.iter().filter(|l| l.symbolic()).count()
        }
    }
}

impl Safe {
    pub(super) fn admits(&self, views: &[View<'_>], owner: usize) -> bool {
        let Some(scope) = &self.scope else {
            return true;
        };
        let view = &views[owner];
        if scope.program_id != view.input.program_id
            || scope
                .instructions
                .as_ref()
                .is_some_and(|names| !names.contains(&view.decoded.node.name))
        {
            return false;
        }
        let Some(w) = &scope.witness else { return true };
        let start = self.declarer;
        if start >= owner {
            return false;
        }
        let Some(witness) = views[start].account(&w.reset_account) else {
            return false;
        };
        view.account(&w.consumer_account) == Some(witness)
            && !views[start + 1..owner].iter().any(|v| v.writes(witness))
    }
}

struct Junction<'a> {
    views: &'a [View<'a>],
    items: &'a [Item],
    state: &'a State,
    a: usize,
    b: usize,
}

impl Junction<'_> {
    /// A matching empty domain is only useful if every earlier potential
    /// depositor is either in this chain or establishes that very reset.
    fn bounded(&self, leg: &Leg, owner: usize, reads: bool) -> bool {
        let Some(domain) = leg.domain() else {
            return false;
        };
        let applicable = |s: &&Safe| {
            s.domain == domain
                && s.declarer <= self.a
                && (!reads || s.declarer < owner)
                && s.admits(self.views, owner)
        };
        let mut entries = self.state.safe.iter().filter(applicable).peekable();
        if entries.peek().is_none() {
            return false;
        }
        for i in 0..self.b {
            if self.items[self.a].members.contains(&i) || self.items[self.b].members.contains(&i) {
                continue;
            }
            let deposits = self.views[i].writes(&domain.account)
                || self.items[i]
                    .outputs
                    .iter()
                    .any(|p| p.value.account == domain.account && p.value.amount != Some(0));
            if deposits && !entries.clone().any(|s| s.declarer == i) {
                return false;
            }
        }
        true
    }

    fn allows(&self, first_survives: bool, rule: Rule) -> bool {
        let a = &self.items[self.a];
        let b = &self.items[self.b];
        let (consumed, surviving_side, far) = if first_survives {
            (b, &a.outputs, &b.outputs)
        } else {
            (a, &b.inputs, &a.inputs)
        };
        if consumed.inputs.len() != consumed.outputs.len()
            || surviving_side.iter().all(|l| l.value.is_creation)
        {
            return false;
        }
        for (k, (out, input)) in a.outputs.iter().zip(&b.inputs).enumerate() {
            if out.symbolic() && !self.bounded(out, self.a, false)
                || input.symbolic() && !self.bounded(input, self.b, true)
            {
                return false;
            }
            // A whole-balance slot has no amount field. Turning it into a
            // concrete debit or receipt would leave that number off the
            // survivor's display even though it exists on the resolved leg.
            if surviving_side[k].argument.is_none()
                && far[k].value.amount.is_some_and(|value| value != 0)
            {
                return false;
            }
            if far[k].symbolic() {
                // A far-side drain must itself be bounded. A downstream fill
                // is bounded by the drain feeding it, even on an exact relay.
                let bounded = if first_survives {
                    self.bounded(input, self.b, true)
                } else {
                    self.bounded(&far[k], self.a, true)
                };
                if !bounded {
                    return false;
                }
                // Never attach an old number to a different token's units.
                if rule == Rule::Symbolic
                    && !surviving_side[k].symbolic()
                    && !far[k].agrees(&surviving_side[k])
                {
                    return false;
                }
            }
        }
        true
    }
}

fn absorb(survivor: &mut Item, consumed: &mut Item, first_survives: bool, rule: Rule) {
    let (near, far) = if first_survives {
        (&mut survivor.outputs, &consumed.outputs)
    } else {
        (&mut survivor.inputs, &consumed.inputs)
    };
    for (target, source) in near.iter_mut().zip(far) {
        let original = &mut target.value;
        let replacement = &source.value;
        if rule == Rule::Numeric {
            original.clone_from(replacement);
        } else {
            original.account.clone_from(&replacement.account);
            if replacement.amount.is_some() {
                original.amount = replacement.amount;
                original.value_kind = replacement.value_kind;
                original
                    .display_amount
                    .clone_from(&replacement.display_amount);
            }
            if replacement.mint.is_some() {
                original.mint.clone_from(&replacement.mint);
            }
            original.is_creation = replacement.is_creation && original.mint.is_none();
        }
    }
    survivor.members.append(&mut consumed.members);
    survivor.members.sort_unstable();
    consumed.consumed = true;
}

pub(super) fn scan(views: &[View<'_>], items: &mut [Item], state: &State) {
    for a in 0..items.len() {
        if items[a].consumed || items[a].pinned || items[a].outputs.is_empty() {
            continue;
        }
        let mut b = a + 1;
        while b < items.len() {
            if items[a].members.contains(&b) {
                b += 1;
                continue;
            }
            if !items[b].consumed {
                if let Some(rule) = junction(&items[a], &items[b]) {
                    let first = keep_first(&items[a], &items[b]);
                    let pair = Junction {
                        views,
                        items,
                        state,
                        a,
                        b,
                    };
                    if pair.allows(first, rule) {
                        let (before, after) = items.split_at_mut(b);
                        if first {
                            absorb(&mut before[a], &mut after[0], true, rule);
                            b = a + 1;
                            continue;
                        }
                        absorb(&mut after[0], &mut before[a], false, rule);
                        break;
                    }
                }
            }
            // Consumed and intent-less instructions still execute.
            if items[a].outputs.iter().any(|leg| {
                views[b].writes(&leg.value.account)
                    || items[b]
                        .legs()
                        .any(|p| p.value.account == leg.value.account)
            }) {
                break;
            }
            b += 1;
        }
    }
}
