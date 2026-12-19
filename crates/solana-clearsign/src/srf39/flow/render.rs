use std::collections::BTreeMap;

use super::super::display::interpolate_template;
use super::super::display::scale_by_decimals;
use super::super::DecimalsSource;
use super::super::UnitSource;
use super::Item;
use super::MetaIntent;
use super::ValueKind;
use super::View;
use crate::DisplayField;

pub(super) fn amount(
    view: &View<'_>,
    path: Option<&str>,
    amount: Option<u64>,
    kind: ValueKind,
    mint: Option<&str>,
) -> String {
    let Some(raw) = amount else {
        return "Entire balance".into();
    };
    if kind == ValueKind::Native {
        return format!("{} SOL", scale_by_decimals(raw.into(), 9));
    }
    let raw_text = || format!("{raw} (raw)");
    let Some(path) = path else { return raw_text() };
    let (argument, member) = path
        .split_once('.')
        .map_or((path, None), |(a, m)| (a, Some(m)));
    let Some(hint) = view
        .rendered
        .hints
        .amounts
        .iter()
        .find(|h| h.argument == argument && h.member.as_deref() == member)
    else {
        return raw_text();
    };
    if let Some(presented) = view
        .rendered
        .presentation
        .token_amounts
        .iter()
        .find(|a| Some(a.field_index) == hint.field_index)
    {
        if presented.mint.as_deref() != mint {
            return raw_text();
        }
        return presented.value.clone();
    }
    match (&hint.decimals, &hint.unit) {
        (DecimalsSource::Literal { value }, unit) if *value <= 19 => {
            let number = scale_by_decimals(raw.into(), *value as usize);
            match unit {
                UnitSource::Literal { value } => format!("{number} {value}"),
                _ => number,
            }
        }
        (
            DecimalsSource::AccountField {
                address,
                resolved: Some(d),
                ..
            },
            _,
        ) if address.as_deref() == mint && *d <= 19 => {
            scale_by_decimals(raw.into(), usize::from(*d))
        }
        _ => raw_text(),
    }
}

fn merged_sentence(view: &View<'_>, item: &Item) -> Option<String> {
    // Re-evaluate the IDL template once. Never replace substrings in a
    // previously interpolated sentence (aliases, repeated amounts, etc.).
    view.rendered.reliable_sentence()?;
    let template = view
        .decoded
        .node
        .display
        .as_ref()?
        .interpolated_intent
        .as_deref()?;
    interpolate_template(template, |root, name| {
        let mut values = item.legs().filter_map(|leg| match root {
            "data" if leg.argument.as_deref() == Some(name) => {
                Some(leg.value.display_amount.as_str())
            }
            "accounts" if leg.account_name == name => Some(leg.value.account.as_str()),
            "accounts" if leg.mint_account_name.as_deref() == Some(name) => {
                leg.value.mint.as_deref()
            }
            _ => None,
        });
        if let Some(value) = values.next() {
            return values.all(|other| other == value).then_some(value);
        }
        // An unbound mint, authority or amount could still refer to the
        // old leg. The structured ports are the only safe review in that case.
        None
    })
}

fn fields(view: &View<'_>, item: &Item) -> Vec<DisplayField> {
    let rendered = view.rendered;
    let mut fields = rendered.canonical.fields.clone();
    for amount in &rendered.presentation.token_amounts {
        fields[amount.field_index].value.clone_from(&amount.value);
    }
    for text in &rendered.presentation.escaped_texts {
        fields[text.field_index].value.clone_from(&text.value);
    }
    if item.members.len() == 1 {
        return fields;
    }

    // Use field indices, never string matching. One argument can represent
    // both legs of a transfer. After a fee-taking relay those values can
    // differ, and both must remain visible.
    let mut updates: BTreeMap<usize, Vec<(&str, &str)>> = BTreeMap::new();
    for (direction, legs) in [("input", &item.inputs), ("output", &item.outputs)] {
        for leg in legs {
            if let Some(index) = rendered
                .hints
                .accounts
                .iter()
                .find(|a| a.name == leg.account_name)
                .and_then(|a| a.field_index)
            {
                updates
                    .entry(index)
                    .or_default()
                    .push((direction, &leg.value.account));
            }
            // The account named by fallbackAccount is the signed mint.
            // A chain of two swaps can change that field as well as the
            // source address. Never retain the intermediate mint's label.
            if let (Some(name), Some(mint)) = (&leg.mint_account_name, &leg.value.mint) {
                if let Some(index) = rendered
                    .hints
                    .accounts
                    .iter()
                    .find(|a| a.name == *name)
                    .and_then(|a| a.field_index)
                {
                    updates.entry(index).or_default().push((direction, mint));
                }
            }
            if let Some(path) = &leg.argument {
                let (name, member) = path
                    .split_once('.')
                    .map_or((path.as_str(), None), |(n, m)| (n, Some(m)));
                if let Some(index) = rendered
                    .hints
                    .amounts
                    .iter()
                    .find(|a| a.argument == name && a.member.as_deref() == member)
                    .and_then(|a| a.field_index)
                {
                    updates
                        .entry(index)
                        .or_default()
                        .push((direction, &leg.value.display_amount));
                }
            }
        }
    }
    for (index, values) in updates.into_iter().rev() {
        let field = &mut fields[index];
        if values.iter().all(|(_, v)| *v == values[0].1) {
            field.value = values[0].1.to_owned();
        } else {
            let label = field.label.clone();
            fields.splice(
                index..=index,
                values.into_iter().map(|(direction, value)| DisplayField {
                    label: format!("{label} ({direction})"),
                    value: value.to_owned(),
                }),
            );
        }
    }
    fields
}

pub(super) fn intent(view: &View<'_>, index: usize, item: Item) -> MetaIntent {
    let sentence = if item.members.len() == 1 {
        view.rendered.reliable_sentence().map(str::to_owned)
    } else {
        merged_sentence(view, &item)
    };
    MetaIntent {
        fields: fields(view, &item),
        survivor_index: index as u32,
        instruction_indices: item.members.into_iter().map(|n| n as u32).collect(),
        intent: view.rendered.canonical.intent.clone(),
        sentence,
        inputs: item.inputs.into_iter().map(|l| l.value).collect(),
        outputs: item.outputs.into_iter().map(|l| l.value).collect(),
    }
}
