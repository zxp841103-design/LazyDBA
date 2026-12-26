## Summary / 变更说明
Briefly describe the bug fix, feature, or documentation change in this PR.  
简述本次 PR 解决的问题、新增的功能或文档变更。

## Related Issue / 关联 Issue
Closes #

## Checklist / 检查清单
- [ ] `npm test` and `npm run build` pass with no TypeScript/build errors / 已运行 `npm test` 与 `npm run build` 且无错误
- [ ] `cargo test --lib` passes / 已运行 `cargo test --lib` 且单元测试通过
- [ ] No real passwords, internal hosts, SSH private keys, or `.ncx`/`.db` test files are included / 未包含任何真实密码、内网地址、私钥或临时测试文件
- [ ] Unit tests and safety checks are added for any database write, SQL generation, encryption, or sync changes / 若涉及高危写操作、SQL 生成、加密或同步逻辑，已补充对应的安全边界或单元测试
- [ ] Bilingual documentation (English + Simplified Chinese) updated if user-facing behavior changed / 若涉及用户可见变更，已同步更新中英双语文档
