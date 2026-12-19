use super::layouts;
use super::Field;
use super::JupiterCandidate;
use super::JupiterStep;
use crate::reader::Reader;

fn tag(r: &mut Reader<'_>, count: u8) -> Option<u8> {
    let n = r.byte()?;
    (n < count).then_some(n)
}

fn slices(r: &mut Reader<'_>) -> Option<()> {
    // RemainingAccountsSlice is two u8s. Don't allocate from a Borsh length.
    let bytes = (r.u32()? as usize).checked_mul(2)?;
    r.take(bytes)?;
    Some(())
}

fn fields(
    r: &mut Reader<'_>,
    layout: &[Field],
    candidates: &mut Vec<JupiterCandidate>,
) -> Option<()> {
    for field in layout {
        match *field {
            Field::Skip(count) => {
                r.take(count)?;
            }
            Field::Tag(count) => {
                tag(r, count)?;
            }
            Field::Bytes => {
                let n = r.u32()? as usize;
                r.take(n)?;
            }
            Field::Slices => slices(r)?,
            Field::OptionalSlices => {
                if tag(r, 2)? != 0 {
                    slices(r)?;
                }
            }
            Field::OptionalByte => {
                if tag(r, 2)? != 0 {
                    r.byte()?;
                }
            }
            Field::Candidates(with_bps) => {
                // CandidateSwap is a separate, non-recursive enum.
                let count = r.u32()? as usize;
                if count == 0 || count > r.0.len() {
                    return None;
                }
                for _ in 0..count {
                    let (venue, layout) = layouts::CANDIDATES.get(usize::from(r.byte()?))?;
                    fields(r, layout, candidates)?;
                    candidates.push(JupiterCandidate {
                        venue: (*venue).to_string(),
                        bps: if with_bps { Some(r.u32()?) } else { None },
                    });
                }
            }
        }
    }
    Some(())
}

pub(super) fn read(r: &mut Reader<'_>, v2: bool) -> Option<Vec<JupiterStep>> {
    let n = r.u32()? as usize;
    if n == 0 || n > r.0.len() / if v2 { 5 } else { 4 } {
        return None;
    }
    // Indices name route legs, not transaction account positions. Split
    // routes may skip numbers and a later leg may return to the source.
    let mut reached = [false; 256];
    reached[0] = true;
    let mut shares = [0u16; 256];
    let mut steps = Vec::with_capacity(n);
    for _ in 0..n {
        let (venue, layout) = layouts::SWAPS.get(usize::from(r.byte()?))?;
        let mut candidates = Vec::new();
        fields(r, layout, &mut candidates)?;
        let bps = if v2 {
            r.u16()?
        } else {
            u16::from(r.byte()?) * 100
        };
        if !(1..=10_000).contains(&bps) {
            return None;
        }
        let input_index = r.byte()?;
        let output_index = r.byte()?;
        let from = usize::from(input_index);
        let to = usize::from(output_index);
        if !reached[from] || from == to || to > n || shares[from] + bps > 10_000 {
            return None;
        }
        reached[to] = true;
        shares[from] += bps;
        steps.push(JupiterStep {
            venue: (*venue).to_string(),
            bps,
            input_index,
            output_index,
            candidates,
        });
    }
    Some(steps)
}
