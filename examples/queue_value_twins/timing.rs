//! Fixed-plan diagnostic. Counts refer to scheduled instants, never to twins.
use hyperghost::queue_value::{Config, Placement};
use std::collections::BTreeMap;
use std::io::{self, Write};

pub(super) fn create(
    path: &std::path::Path,
) -> io::Result<flate2::write::GzEncoder<std::fs::File>> {
    Ok(flate2::write::GzEncoder::new(
        std::fs::File::create_new(path)?,
        flate2::Compression::default(),
    ))
}

fn p95(mut samples: Vec<u64>) -> String {
    samples.sort_unstable();
    let rank = (95 * samples.len()).div_ceil(100);
    if rank == 0 {
        return "n/a".into();
    }
    samples[rank - 1].to_string()
}

pub(super) fn write(
    w: &mut impl Write,
    cfg: &Config,
    placements: &[Placement],
) -> io::Result<String> {
    writeln!(
        w,
        "instant_ns,horizon_ns,placed_ns,placed_block,shared_instants,twins,placement_lag_ns,nominal_exposure_ns,marked_ns,marked_block,mark_lateness_ns,elapsed_ns,has_mid,state"
    )?;
    let planned = cfg.last_ns / cfg.every_ns + 1;
    let mut sharing = BTreeMap::<_, usize>::new();
    for p in placements {
        *sharing.entry(p.placed_block).or_default() += 1;
    }
    let empty = placements.iter().filter(|p| p.twins == 0).count();
    let lags = placements
        .iter()
        .map(|p| p.placed_ns - p.instant_ns)
        .collect();
    let mut summary = vec![format!(
        "planned={planned} reached={} empty={empty} placement_blocks={} placement_lag_p95_ns={}",
        placements.len(),
        sharing.len(),
        p95(lags)
    )];
    for (h, &dt) in cfg.horizons_ns.iter().enumerate() {
        let mut zero = 0;
        let mut no_mid = 0;
        let mut late = Vec::new();
        for i in 0..planned {
            let instant = i * cfg.every_ns;
            let Some(p) = usize::try_from(i).ok().and_then(|i| placements.get(i)) else {
                writeln!(w, "{instant},{dt},,,,,,,,,,,,unreached")?;
                continue;
            };
            debug_assert_eq!(p.instant_ns, instant);
            let lag = p.placed_ns - instant;
            let exposure = dt.saturating_sub(lag);
            zero += usize::from(exposure == 0);
            write!(
                w,
                "{instant},{dt},{},{},{},{},{lag},{exposure},",
                p.placed_ns, p.placed_block, sharing[&p.placed_block], p.twins
            )?;
            if let Some(mark) = p.marks[h] {
                let delay = mark.marked_ns - (instant + dt);
                late.push(delay);
                no_mid += usize::from(!mark.has_mid);
                writeln!(
                    w,
                    "{},{},{delay},{},{},closed",
                    mark.marked_ns,
                    mark.marked_block,
                    mark.marked_ns - p.placed_ns,
                    u8::from(mark.has_mid)
                )?;
            } else {
                writeln!(w, ",,,,,unclosed")?;
            }
        }
        summary.push(format!(
            "horizon_ns={dt} zero_exposure={zero} closed={} no_mid={no_mid} unclosed={} mark_lateness_p95_ns={}",
            late.len(), placements.len() - late.len(), p95(late)
        ));
    }
    Ok(summary.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperghost::queue_value::Mark;

    #[test]
    fn full_grid_distinguishes_unobserved_empty_and_coalesced_rows() {
        let cfg = Config {
            start_ns: 100,
            every_ns: 10,
            last_ns: 20,
            horizons_ns: vec![10, 20],
        };
        let placement = |instant_ns| Placement {
            instant_ns,
            placed_ns: 15,
            placed_block: 3,
            twins: 0,
            marks: vec![
                (instant_ns == 0).then_some(Mark {
                    marked_ns: 15,
                    marked_block: 3,
                    has_mid: false,
                }),
                None,
            ],
        };
        let mut out = Vec::new();
        let summary = write(&mut out, &cfg, &[placement(0), placement(10)]).unwrap();
        let csv = String::from_utf8(out).unwrap();
        let rows: Vec<_> = csv.lines().collect();
        assert_eq!(rows.len(), 7);
        for row in &rows {
            assert_eq!(row.split(',').count(), 14, "{row}");
        }
        assert_eq!(rows[1], "0,10,15,3,2,0,15,0,15,3,5,0,0,closed");
        assert_eq!(rows[2], "10,10,15,3,2,0,5,5,,,,,,unclosed");
        assert!(rows[3].ends_with(",unreached"));
        assert!(summary.contains("planned=3 reached=2 empty=2 placement_blocks=1"));
        assert!(summary.contains("zero_exposure=1 closed=1 no_mid=1 unclosed=1"));
        assert!(summary.contains("mark_lateness_p95_ns=n/a"));
    }
}
