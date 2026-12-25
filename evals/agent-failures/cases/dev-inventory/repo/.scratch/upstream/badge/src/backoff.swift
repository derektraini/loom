func wait(attempt: Int) -> Int {
    let retry_after = attempt * 35
    return retry_after
}
