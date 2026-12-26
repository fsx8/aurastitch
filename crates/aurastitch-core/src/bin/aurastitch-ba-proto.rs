use std::io::Read as _;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut input = String::new();
    std::io::stdin().read_to_string(&mut input)?;

    let v: serde_json::Value = serde_json::from_str(&input)?;
    let version = v.get("version").and_then(|v| v.as_u64()).unwrap_or(1);

    let out = match version {
        2 => {
            let obs: aurastitch_core::observations::schema::ObservationsV2 =
                serde_json::from_value(v)?;
            let res = aurastitch_core::ba::solve_observations_tracks_v2(
                &obs,
                aurastitch_core::ba::BaOptions::default(),
            )?;
            serde_json::to_string(&res)?
        }
        _ => {
            let obs: aurastitch_core::observations::schema::ObservationsV1 =
                serde_json::from_value(v)?;
            let res = aurastitch_core::ba::solve_observations_tracks_v1(
                &obs,
                aurastitch_core::ba::BaOptions::default(),
            )?;
            serde_json::to_string(&res)?
        }
    };
    print!("{out}");
    Ok(())
}
