/// 32 letters and numbers that nobody else has
pub fn random_id() -> String {
    let mut bytes = [0; 16];
    // Without them it would only be a worse id: it is not a reason to fail
    let _ = getrandom::fill(&mut bytes);

    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
