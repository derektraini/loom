pub fn wait(attempt: u32) -> u64 {
    let retry_after = attempt * 10;
    retry_after as u64
}
