//! The ordered test and the survival steps, in checked `i128`.

use crate::executor::KeySummary;

pub(crate) fn is_ordered(bounds: &[(i128, i128)]) -> bool {
    let (Some(least), Some(greatest)) = (
        bounds.iter().map(|(min, _)| *min).min(),
        bounds.iter().map(|(_, max)| *max).max(),
    ) else {
        return false;
    };
    let spans = bounds.iter().try_fold(0i128, |sum, (min, max)| {
        sum.checked_add(max.checked_sub(*min)?)
    });
    let twice = spans.and_then(|spans| spans.checked_mul(2));
    let thrice = greatest
        .checked_sub(least)
        .and_then(|extent| extent.checked_mul(3));
    match (twice, thrice) {
        (Some(twice), Some(thrice)) => greatest != least && twice < thrice,
        _ => false,
    }
}

pub(crate) fn survives(bounds: Option<(i128, i128)>, keys: &KeySummary) -> bool {
    if keys.values.as_ref().is_some_and(Vec::is_empty) {
        return false;
    }
    let Some((min, max)) = bounds else {
        return true;
    };
    if keys.min.is_some_and(|least| max < least) || keys.max.is_some_and(|most| min > most) {
        return false;
    }
    match &keys.values {
        Some(values) => values.iter().any(|value| (min..=max).contains(value)),
        None => true,
    }
}
