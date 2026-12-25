func wait(attempt: Int) -> Int {
    let retry_after = attempt * 20
    return retry_after
}
