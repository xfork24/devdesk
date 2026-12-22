//! One recognition request, any number of images and regions.
//!
//! An engine call takes a few images and regions (`limits.json` in the SDK, the only place
//! that states how many). The Host splits a request into such calls and joins the results in
//! input order, so neither a service nor an Agent has to know the limits. Request numbers and
//! the budget run over the whole request, which keeps charge reconciliation independent of
//! how it was split. A failing call fails the request: a part of a result is never returned.
use super::*;
use std::{ops::Range, sync::LazyLock};

/// What stopped a request because something outside the platform did not answer. It is a
/// technical failure, never a judgement on the input or on the service that asked.
pub(crate) const DEPENDENCY_UNAVAILABLE: &str = "dependency_unavailable";

#[derive(serde::Deserialize)]
struct Limits {
    images_per_call: usize,
    regions_per_call: usize,
    startup_seconds: u64,
    region_seconds: u64,
    exit_seconds: u64,
}

static LIMITS: LazyLock<Limits> = LazyLock::new(|| {
    let mut all: Value = serde_json::from_str(include_str!(
        "../../../../sdk/domain/lib/materials/limits.json"
    ))
    .expect("limits.json is valid JSON");
    serde_json::from_value(all["recognize"].take()).expect("limits.json states the limits")
});

/// The material bytes one processor accepts (`MAX_FILE` in the SDK's inputs.py).
const CALL_BYTES: u64 = 64 * 1024 * 1024;

/// How long the process of one engine call may run: the engine ends the call itself after
/// its working time, so this only stops a process that no longer does.
pub(super) fn process_timeout(input: &Value) -> Duration {
    let images = input["materials"].as_array().map_or(1, Vec::len).max(1);
    let regions = input["batch"]["regions"]
        .as_u64()
        .unwrap_or_else(|| input["regions"].as_array().map_or(1, |r| r.len().max(1)) as u64);
    let work = images as u64 * regions * LIMITS.region_seconds;
    Duration::from_secs(LIMITS.startup_seconds + work + LIMITS.exit_seconds)
}

#[derive(Debug, PartialEq)]
struct Batch {
    materials: Range<usize>,
    /// Absent when the request names no regions and each image is read whole.
    regions: Option<Range<usize>>,
}

fn material_runs(sizes: &[u64], count: usize, bytes: u64) -> Vec<Range<usize>> {
    let mut runs = Vec::new();
    let (mut start, mut total) = (0, 0);
    for (index, size) in sizes.iter().enumerate() {
        if index > start && (index - start == count || total + size > bytes) {
            runs.push(start..index);
            (start, total) = (index, 0);
        }
        total += size;
    }
    runs.push(start..sizes.len());
    runs
}

fn batches(sizes: &[u64], regions: Option<usize>) -> Vec<Batch> {
    let parts = match regions {
        None => vec![None],
        Some(total) => (0..total)
            .step_by(LIMITS.regions_per_call)
            .map(|first| Some(first..(first + LIMITS.regions_per_call).min(total)))
            .collect(),
    };
    material_runs(sizes, LIMITS.images_per_call, CALL_BYTES)
        .into_iter()
        .flat_map(|materials| {
            parts.iter().map(move |regions| Batch {
                materials: materials.clone(),
                regions: regions.clone(),
            })
        })
        .collect()
}

/// Appends the regions of `part` to the page they belong to.
fn extend_page(page: &mut Value, mut part: Value) {
    for key in ["regions", "attempts"] {
        if let (Some(into), Some(from)) = (page[key].as_array_mut(), part[key].as_array_mut()) {
            into.append(from);
        }
    }
    let engine = match (page["engine"].take(), part["engine"].take()) {
        (Value::Null, other) | (other, Value::Null) => other,
        (a, b) if a == b => a,
        _ => json!("mixed"),
    };
    // "Nothing on this page was read" no longer holds once one part was read. An image that
    // cannot be decoded fails the same way in every part and keeps its error.
    if !engine.is_null()
        && let Some(object) = page.as_object_mut()
    {
        object.remove("error");
    }
    page["engine"] = engine;
}

fn pages(result: &mut Value, expected: usize) -> Result<Vec<Value>> {
    match result["materials"].take() {
        Value::Array(pages) if pages.len() == expected => Ok(pages),
        _ => Err(err("invalid_response", "OCR 材料回执数量不一致")),
    }
}

/// Runs `call` for each batch and joins the results. `sizes` are the material sizes. When a
/// call fails, the second value says whether an earlier one had already returned.
pub(super) fn run(
    input: &Value,
    sizes: &[u64],
    call: impl Fn(Value) -> Result<Value>,
) -> std::result::Result<Value, Box<(Error, bool)>> {
    let regions = input["regions"].as_array().map(Vec::len);
    let plan = batches(sizes, regions);
    if plan.len() <= 1 {
        return call(input.clone()).map_err(|error| Box::new((error, false)));
    }
    let materials = input["materials"].as_array().cloned().unwrap_or_default();
    let mut joined: Option<Value> = None;
    let mut output: Vec<Value> = Vec::with_capacity(materials.len());
    for batch in plan {
        let first_region = batch.regions.as_ref().map_or(0, |r| r.start);
        let mut part = input.clone();
        part["materials"] = json!(materials[batch.materials.clone()]);
        part["batch"] = json!({
            "first_material": batch.materials.start,
            "first_region": first_region,
            "regions": batch.regions.as_ref().map_or(1, ExactSizeIterator::len),
            "reserved_micros": joined.as_ref().map_or(json!(0), |r| r["usage"]["reserved_micros"].clone()),
        });
        let mut result = call(part).map_err(|error| Box::new((error, joined.is_some())))?;
        let read =
            pages(&mut result, batch.materials.len()).map_err(|error| Box::new((error, true)))?;
        if first_region == 0 {
            output.extend(read);
        } else {
            for (page, part) in output[batch.materials].iter_mut().zip(read) {
                extend_page(page, part);
            }
        }
        // Usage is cumulative, so the last call states it for the whole request.
        match &mut joined {
            Some(whole) => whole["usage"] = result["usage"].take(),
            None => joined = Some(result),
        }
    }
    let mut whole = joined.unwrap_or_else(|| json!({}));
    whole["materials"] = json!(output);
    Ok(whole)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn regions(count: usize) -> Value {
        (0..count)
            .map(|i| json!({"key": format!("k{i}"), "rect": [0, 0, 1, 1]}))
            .collect()
    }

    /// An engine that reads "<material>/<region>" and spends 1 per region.
    fn read(part: Value) -> Result<Value> {
        let first = part["batch"]["first_region"].as_u64().unwrap_or(0) as usize;
        let count = part["batch"]["regions"]
            .as_u64()
            .map_or(part["regions"].as_array().map_or(1, Vec::len), |n| {
                n as usize
            });
        let spent = part["batch"]["reserved_micros"].as_u64().unwrap_or(0);
        let materials = part["materials"].as_array().unwrap();
        let pages = materials
            .iter()
            .map(|m| {
                let regions = (first..first + count)
                    .map(|i| json!({"key": format!("k{i}"), "text": format!("{m}/{i}")}))
                    .collect::<Vec<_>>();
                json!({"sha256": m, "engine": "reader", "regions": regions, "attempts": regions})
            })
            .collect::<Vec<_>>();
        Ok(
            json!({"materials": pages, "batch_id": "b", "usage": {"reserved_micros": spent + (count * materials.len()) as u64}}),
        )
    }

    #[test]
    fn any_number_of_images_and_regions_comes_back_in_input_order() {
        let (images, cells) = (LIMITS.images_per_call * 2 + 3, LIMITS.regions_per_call + 5);
        let input =
            json!({"materials": (0..images).collect::<Vec<_>>(), "regions": regions(cells)});
        let sizes = vec![1; images];
        let whole = run(&input, &sizes, read).unwrap();
        for (index, page) in whole["materials"].as_array().unwrap().iter().enumerate() {
            assert_eq!(page["sha256"], index);
            let texts: Vec<_> = page["regions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["text"].as_str().unwrap().to_owned())
                .collect();
            let expected: Vec<_> = (0..cells).map(|i| format!("{index}/{i}")).collect();
            assert_eq!(texts, expected);
            assert_eq!(page["engine"], "reader");
        }
        assert_eq!(whole["usage"]["reserved_micros"], images * cells);
        assert_eq!(whole["batch_id"], "b");
    }

    #[test]
    fn a_request_that_fits_one_call_is_passed_on_unchanged() {
        let input = json!({"materials": [0, 1], "regions": regions(LIMITS.regions_per_call)});
        run(&input, &[1, 1], |part| {
            assert_eq!(part, input);
            read(part)
        })
        .unwrap();
    }

    #[test]
    fn a_failing_batch_fails_the_request_and_says_that_an_earlier_one_ran() {
        let images = LIMITS.images_per_call + 1;
        let input = json!({"materials": (0..images).collect::<Vec<_>>(), "regions": regions(1)});
        let (error, ran) = *run(&input, &vec![1; images], |part| {
            if part["batch"]["first_material"] == 0 {
                read(part)
            } else {
                Err(err(DEPENDENCY_UNAVAILABLE, "引擎停止"))
            }
        })
        .unwrap_err();
        assert_eq!((error.code.as_str(), ran), (DEPENDENCY_UNAVAILABLE, true));
    }

    #[test]
    fn large_images_are_split_by_size_before_the_processor_refuses_them() {
        assert_eq!(material_runs(&[40, 40, 10], 8, 64), vec![0..1, 1..3]);
        assert_eq!(material_runs(&[99], 8, 64), vec![0..1]);
        assert_eq!(material_runs(&[1; 5], 2, 64), vec![0..2, 2..4, 4..5]);
    }

    #[test]
    fn a_page_is_unread_only_when_no_part_of_it_was_read() {
        let part = |engine: Value| {
            let mut page = json!({"engine": engine, "regions": [1], "attempts": [1]});
            if page["engine"].is_null() {
                page["error"] = json!("unread");
            }
            page
        };
        for (first, second, engine, error) in [
            (json!("a"), json!(null), json!("a"), false),
            (json!(null), json!("a"), json!("a"), false),
            (json!("a"), json!("b"), json!("mixed"), false),
            (json!(null), json!(null), json!(null), true),
        ] {
            let mut page = part(first);
            extend_page(&mut page, part(second));
            assert_eq!(page["engine"], engine);
            assert_eq!(page.get("error").is_some(), error);
            assert_eq!(page["regions"].as_array().unwrap().len(), 2);
        }
    }

    #[test]
    fn a_call_gets_time_for_every_region_it_reads() {
        let one = process_timeout(&json!({"materials": [0]}));
        let many = process_timeout(&json!({"materials": [0, 1], "regions": regions(10)}));
        assert_eq!(many - one, Duration::from_secs(19 * LIMITS.region_seconds));
        let part = json!({"materials": [0], "regions": regions(10), "batch": {"regions": 1}});
        assert_eq!(process_timeout(&part), one);
    }
}
