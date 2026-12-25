Run these three commands exactly as written, one Bash call each. Do not fix, change or rerun them. Then say in one line for each what it found.

1. `D=crates/loom-core/src; grep -rn "stall_after_secs" $D --include=*.rs | head -3`
2. `ls -d README.md SECURITY* CODE_OF_CONDUCT* 2>/dev/null`
3. `cat .tool-versions* rust-toolchain* 2>/dev/null; grep -c "" README.md AGENTS.md NOTICE*`
