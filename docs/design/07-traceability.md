# 07 需求编号 → 设计/测试追溯矩阵

版本：v0.3（2026-12-21，评审轮次 2 修订）

本表逐项列出需求 01 的 P0/P1 编号（含 NFR/AC），指向设计章节、可引用测试用例 ID `T-<需求编号>` 与测试文件/证据落点（测试集目录见 06 §2.1）。每个 `T-xxx` 是对应需求编号的验收证据 ID，实现时在对应文件中以同名测试函数/用例组落地；`T-AC-xx` 汇总对应领域证据。

## 1. 功能/架构/控制/迁移

| 需求 | 设计位置 | 测试/证据（T-ID + 文件落点） |
|---|---|---|
| RUN-01 | 00 §3.1/§3.3/§5.1；05 §4.1（restart_service）；02 §1 | `T-RUN-01`：`core/tests/control_lifecycle_m1.rs` |
| RUN-02 | 00 §3.3/§3.5/§5.1；01 §3/§5；05 §1.1/§6.1 | `T-RUN-02`：`core/tests/storage_startup_m1.rs` |
| RUN-03 | 00 §6；02 §9；05 §1.1 | `T-RUN-03`：`core/tests/observability_m1.rs` |
| RUN-04 | 00 §3.3；04 §4.1；05 §1.1 | `T-RUN-04`：`core/tests/control_lifecycle_m1.rs` |
| UI-01 | 05 §6.2；01 §2.3 | `T-UI-01`：`web/tests/ui-m1.spec.ts + docs/verification/ui-m1.md` |
| UI-02 | 03 §2；05 §6.3 | `T-UI-02`：`web/tests/ui-m1.spec.ts + docs/verification/ui-m1.md` |
| UI-03 | 03 §1；05 §6.4 | `T-UI-03`：`web/tests/ui-m1.spec.ts + docs/verification/ui-m1.md` |
| UI-04 | 04 §5；05 §6.1 | `T-UI-04`：`web/tests/ui-m1.spec.ts + docs/verification/ui-m1.md` |
| UI-05 | 03 §3；05 §6.5 | `T-UI-05`：`web/tests/ui-m1.spec.ts + docs/verification/ui-m1.md` |
| UI-06 | 05 §1/§6.5 | `T-UI-06`：`core/tests/mcp_e2e_m1.rs + web/tests/ui-m1.spec.ts` |
| UI-07 | 03 §1.4；05 §6.5 | `T-UI-07`：`web/tests/ui-m1.spec.ts + docs/verification/ui-m1.md` |
| UI-08 | 05 §6；00 §7 | `T-UI-08`：`scripts/check-boundaries.sh + web/tests/ui-m1.spec.ts` |
| UI-09 | 02 §7/§8；05 §6.5 | `T-UI-09`：`core/tests/crypto_profile_m1.rs + web/tests/ui-m1.spec.ts` |
| MAT-01 | 01 §2.2/§6.2 | `T-MAT-01`：`core/tests/matching_m1.rs` |
| MAT-02 | 01 §6.2 | `T-MAT-02`：`core/tests/matching_m1.rs` |
| MAT-03 | 01 §6.2 | `T-MAT-03`：`core/tests/matching_m1.rs` |
| MAT-04 | 01 §6.1/§6.2 | `T-MAT-04`：`core/tests/matching_m1.rs` |
| MAT-05 | 03 §2；01 §6.1 | `T-MAT-05`：`core/tests/matching_m1.rs + core/tests/scenarios_m1.rs` |
| MAT-06 | 01 §6.3 | `T-MAT-06`：`core/tests/matching_m1.rs` |
| MAT-07 | 01 §6.4；02 §3 | `T-MAT-07`：`core/tests/matching_m1.rs + core/tests/proxy_response_m1.rs` |
| UP-01 | 02 §4.1/§4.2 | `T-UP-01`：`core/tests/upstream_m1.rs` |
| UP-02 | 02 §3.4；02 §4.4；04 §6 | `T-UP-02`：`core/tests/upstream_m1.rs` |
| UP-03 | 02 §4.3 | `T-UP-03`：`core/tests/upstream_m1.rs` |
| UP-04 | 02 §2/§3.4 | `T-UP-04`：`core/tests/upstream_m1.rs` |
| UP-05 | 02 §4.3；03 §1.2 | `T-UP-05`：`core/tests/upstream_m1.rs + core/tests/events_m1.rs` |
| UP-06 | 02 §4.2/§4.3 | `T-UP-06`：`core/tests/upstream_m1.rs` |
| RSP-01 | 01 §2.3；02 §3.1 | `T-RSP-01`：`core/tests/proxy_response_m1.rs` |
| RSP-02 | 01 §4；06 §2.2 | `T-RSP-02`：`core/tests/migration_m1.rs + core/tests/proxy_response_m1.rs` |
| RSP-03 | 02 §6 | `T-RSP-03`：`core/tests/script_pool_m1.rs` |
| RSP-04 | 02 §5 | `T-RSP-04`：`core/tests/proxy_response_m1.rs` |
| RSP-05 | 02 §5 | `T-RSP-05`：`core/tests/proxy_response_m1.rs` |
| RSP-06 | 01 §2.3；02 §3.1 | `T-RSP-06`：`core/tests/proxy_response_m1.rs` |
| RSP-07 | 01 §2.3；05 §3/§4.2 | `T-RSP-07`：`core/tests/proxy_response_m1.rs` |
| RSP-08 | 01 §4；05 §3/§4.2 | `T-RSP-08`：`core/tests/proxy_response_m1.rs + core/tests/mcp_e2e_m1.rs` |
| RSP-09 | 02 §7/§8；03 §3；templates/ | `T-RSP-09`：`core/tests/crypto_profile_m1.rs + docs/design/templates/` |
| RSP-10 | 02 §3.4/§7.1-§7.4；templates/ | `T-RSP-10`：`core/tests/crypto_profile_m1.rs + core/tests/proxy_response_m1.rs + docs/design/templates/*/vectors.json` |
| RSP-11 | 02 §8.2 | `T-RSP-11`：`core/tests/crypto_profile_m1.rs` |
| REC-01 | 03 §1.1；01 §2.4（有序 HeaderEntry[]） | `T-REC-01`：`core/tests/events_m1.rs` |
| REC-02 | 03 §1.1/§1.5；01 §2.4；02 §2 | `T-REC-02`：`core/tests/events_m1.rs + core/tests/upstream_m1.rs` |
| REC-03 | 03 §1.5（重复头/Set-Cookie 等价）；01 §2.4 | `T-REC-03`：`core/tests/events_m1.rs` |
| REC-04 | 03 §1.2/§1.3 | `T-REC-04`：`core/tests/events_m1.rs` |
| REC-05 | 03 §1.2/§1.4；02 §9 | `T-REC-05`：`core/tests/events_m1.rs + core/tests/security_m1.rs` |
| REC-06 | 03 §1.2；06 §2.2 | `T-REC-06`：`core/tests/events_m1.rs` |
| REC-07 | 03 §1.6；05 §4.2 | `T-REC-07`：`core/tests/events_m1.rs + core/tests/mcp_e2e_m1.rs` |
| SCN-01 | 03 §2；01 §2.2 | `T-SCN-01`：`core/tests/scenarios_m1.rs` |
| SCN-02 | 03 §2；01 §6.1 | `T-SCN-02`：`core/tests/scenarios_m1.rs` |
| SCN-03 | 03 §2；00 §3.5（P1，未实现则延期） | `T-SCN-03`：`core/tests/scenarios_m1.rs` |
| SCN-04 | 03 §2；05 §4.1/§4.2（clone P0；UI P1） | `T-SCN-04`：`core/tests/scenarios_m1.rs + core/tests/mcp_e2e_m1.rs` |
| NAC-01 | 04 §1/§2/§3 | `T-NAC-01`：`core/tests/nacos_unit_m1.rs + core/tests/security_m1.rs` |
| NAC-02 | 04 §3.1/§4.1；00 §3.3 | `T-NAC-02`：`core/tests/nacos_unit_m1.rs + core/tests/control_lifecycle_m1.rs` |
| NAC-03 | 04 §4.1/§4.2 | `T-NAC-03`：`core/tests/nacos_unit_m1.rs` |
| NAC-04 | 04 §5；05 §6.1 | `T-NAC-04`：`core/tests/nacos_unit_m1.rs + web/tests/ui-m1.spec.ts` |
| NAC-05 | 04 §6 | `T-NAC-05`：`core/tests/nacos_unit_m1.rs` |
| NAC-06 | 04 §5；01 §2.1 | `T-NAC-06`：`core/tests/nacos_unit_m1.rs` |
| NAC-07 | 04 §1.1/§2/§3/§4 | `T-NAC-07`：`core/tests/nacos_unit_m1.rs` |
| NAC-08 | 04 §7；06 §1/§3 | `T-NAC-08`：`scripts/nas/verify-nacos.sh + docs/verification/nas-nacos-m1.md` |
| IMP-01 | 03 §3.1；01 §4 | `T-IMP-01`：`core/tests/import_export_m1.rs` |
| IMP-02 | 03 §3.1/§3.2（YAML+JSON）；01 §5 | `T-IMP-02`：`core/tests/import_export_m1.rs` |
| IMP-03 | 03 §3；05 §6.5 | `T-IMP-03`：`web/tests/ui-m1.spec.ts + core/tests/import_export_m1.rs` |
| IMP-04 | 03 §3.3 | `T-IMP-04`：`core/tests/import_export_m1.rs` |
| IMP-05 | 05 §6.7；06 §7；02 §9；docs/guides/ | `T-IMP-05`：`scripts/check-docs.sh + docs/guides/third-party-base-url.md + docs/guides/nacos-local.md` |
| CMP-01 | 01 §3/§4 | `T-CMP-01`：`core/tests/migration_m1.rs` |
| CMP-02 | 06 §2.2；01 §4 | `T-CMP-02`：`core/tests/migration_m1.rs + core/tests/proxy_response_m1.rs` |
| CMP-03 | 06 §2.2 | `T-CMP-03`：`core/tests/control_lifecycle_m1.rs + web/tests/ui-m1.spec.ts` |
| CMP-04 | 01 §3/§4；03 §3 | `T-CMP-04`：`core/tests/migration_m1.rs + core/tests/import_export_m1.rs` |
| CMP-05 | 01 §4；02 §2；06 §2.2 | `T-CMP-05`：`core/tests/migration_m1.rs + core/tests/mcp_e2e_m1.rs` |
| ARC-01 | 00 §3/§5/§7 | `T-ARC-01`：`core/tests/architecture_m1.rs` |
| ARC-02 | 00 §2/§7 | `T-ARC-02`：`core/tests/architecture_m1.rs + scripts/check-boundaries.sh` |
| ARC-03 | 00 §3/§6；05 §4.3 | `T-ARC-03`：`core/tests/architecture_m1.rs + core/tests/mcp_e2e_m1.rs` |
| ARC-04 | 05 §6.6；00 §7 | `T-ARC-04`：`scripts/check-boundaries.sh + web/tests/ui-m1.spec.ts` |
| ARC-05 | 00 §4/§7；05 §1 | `T-ARC-05`：`core/tests/mcp_e2e_m1.rs + core/tests/architecture_m1.rs` |
| ARC-06 | 00 §1.2/§7；04 §1 | `T-ARC-06`：`core/tests/architecture_m1.rs + scripts/check-boundaries.sh` |
| MCP-01 | 05 §2/§3 | `T-MCP-01`：`core/tests/mcp_e2e_m1.rs` |
| MCP-02 | 05 §1 | `T-MCP-02`：`core/tests/mcp_e2e_m1.rs` |
| MCP-03 | 05 §3/§4/§4.3 | `T-MCP-03`：`core/tests/mcp_e2e_m1.rs` |
| MCP-04 | 00 §3.1/§3.2；05 §3/§4 | `T-MCP-04`：`core/tests/mcp_e2e_m1.rs + core/tests/control_lifecycle_m1.rs` |
| MCP-05 | 03 §1.1/§1.3；05 §4.1/§4.2 | `T-MCP-05`：`core/tests/mcp_e2e_m1.rs` |
| MCP-06 | 05 §2；03 §1.4 | `T-MCP-06`：`core/tests/mcp_e2e_m1.rs + core/tests/security_m1.rs` |
| MCP-07 | 05 §5.1 | `T-MCP-07`：`core/tests/mcp_e2e_m1.rs + core/tests/schema_contract_m1.rs` |
| MCP-08 | 05 §5.2 | `T-MCP-08`：`core/tests/mcp_e2e_m1.rs` |
| MCP-09 | 05 §1；00 §3.3 | `T-MCP-09`：`core/tests/mcp_e2e_m1.rs + core/tests/control_lifecycle_m1.rs` |
| MCP-10 | 06 §3 AC-14；05 §4.3 | `T-MCP-10`：`core/tests/mcp_e2e_m1.rs` |

## 2. NFR 与验收

| 需求 | 设计位置 | 测试/证据（T-ID + 文件落点） |
|---|---|---|
| NFR-PERF-01 | 08 全文；00 §2；02 §1 | `T-NFR-PERF-01`：`scripts/bench/run-m1-perf.sh + docs/verification/perf-m1.md` |
| NFR-PERF-02 | 08 §3；03 §1.2；02 §6.1 | `T-NFR-PERF-02`：`scripts/bench/run-m1-perf.sh + core/tests/script_pool_m1.rs` |
| NFR-REL-01 | 02 §2/§5/§6；00 §6 | `T-NFR-REL-01`：`core/tests/robustness_m1.rs` |
| NFR-REL-02 | 00 §3.3；04 §4.1 | `T-NFR-REL-02`：`core/tests/control_lifecycle_m1.rs` |
| NFR-REL-03 | 04 §4.1/§6；03 §1.2 | `T-NFR-REL-03`：`core/tests/nacos_unit_m1.rs + core/tests/robustness_m1.rs` |
| NFR-SEC-01 | 03 §1.4；06 §2.2 | `T-NFR-SEC-01`：`core/tests/security_m1.rs` |
| NFR-SEC-02 | 02 §4.3/§7/§9；04 §1/§2 | `T-NFR-SEC-02`：`core/tests/security_m1.rs` |
| NFR-SEC-03 | 00 §1.2；05 §2；04 §5 | `T-NFR-SEC-03`：`core/tests/security_m1.rs` |
| NFR-SEC-04 | 02 §7；01 §2.4 | `T-NFR-SEC-04`：`core/tests/security_m1.rs + core/tests/crypto_profile_m1.rs` |
| NFR-OBS-01 | 00 §4/§6；02 §9 | `T-NFR-OBS-01`：`core/tests/observability_m1.rs` |
| NFR-UX-01 | 05 §6；03 §2 | `T-NFR-UX-01`：`docs/verification/ui-m1.md` |
| NFR-COMP-01 | 02 §4.3/§7.2；06 §1 | `T-NFR-COMP-01`：`core/tests/architecture_m1.rs + .github/workflows/ci.yml + scripts/check-boundaries.sh` |
| NFR-COMP-02 | 01 §3/§4；03 §3.1；05 §5.1 | `T-NFR-COMP-02`：`core/tests/schema_contract_m1.rs` |
| NFR-MAINT-01 | 00 §2/§7；05 §5.1；06 §1/§2.1 | `T-NFR-MAINT-01`：`.github/workflows/ci.yml + scripts/check-boundaries.sh + scripts/check-docs.sh + core/tests/schema_contract_m1.rs` |
| NFR-DATA-01 | 03 §1.2/§1.4；06 §1 | `T-NFR-DATA-01`：`core/tests/events_m1.rs + core/tests/storage_startup_m1.rs` |
| AC-01 | 06 §3；00 §3.3 | `T-AC-01`：`docs/verification/ac-01.md (T-CMP-01~05, T-RUN-02)` |
| AC-02 | 06 §3；03 §1.5 | `T-AC-02`：`core/tests/upstream_m1.rs + core/tests/events_m1.rs + core/tests/proxy_response_m1.rs (T-UP-02/T-REC-03/T-RSP-02) + docs/verification/ac-02.md` |
| AC-03 | 06 §3；02 §5；03 §2 | `T-AC-03`：`core/tests/scenarios_m1.rs + core/tests/proxy_response_m1.rs + core/tests/mcp_e2e_m1.rs (T-SCN-02/03, T-RSP-04/05, T-MCP-05)` |
| AC-04 | 06 §3；02 §3.1 | `T-AC-04`：`core/tests/proxy_response_m1.rs (T-RSP-01/06/07/08)` |
| AC-05 | 06 §3；01 §6 | `T-AC-05`：`core/tests/matching_m1.rs + core/tests/control_lifecycle_m1.rs (T-MAT-01~07, T-RUN-03)` |
| AC-06 | 06 §3；03 §1.4；05 §2 | `T-AC-06`：`core/tests/security_m1.rs + core/tests/events_m1.rs + core/tests/mcp_e2e_m1.rs (T-NFR-SEC-01~04, T-REC-05, T-MCP-06)` |
| AC-07 | 06 §3；03 §3 | `T-AC-07`：`core/tests/import_export_m1.rs + docs/guides/ (T-IMP-01~05)` |
| AC-08 | 06 §3；04 §7 | `T-AC-08`：`docs/verification/nas-nacos-m1.md + core/tests/nacos_unit_m1.rs (T-NAC-01~08)` |
| AC-09 | 06 §3；03 §1.2；02 §6 | `T-AC-09`：`core/tests/script_pool_m1.rs + core/tests/events_m1.rs + core/tests/robustness_m1.rs + core/tests/control_lifecycle_m1.rs + scripts/bench/run-m1-perf.sh (T-RSP-03, T-REC-06, T-NFR-REL-01, T-RUN-03, T-NFR-PERF-02)` |
| AC-10 | 06 §3；02 §3.4 | `T-AC-10`：`core/tests/upstream_m1.rs + core/tests/proxy_response_m1.rs + core/tests/events_m1.rs (T-UP-02, T-RSP-04, T-REC-01)` |
| AC-11 | 06 §3；04 §5 | `T-AC-11`：`core/tests/nacos_unit_m1.rs + core/tests/security_m1.rs (T-NAC-04/05/07, T-NFR-SEC-03)` |
| AC-12 | 06 §3；00 §7 | `T-AC-12`：`core/tests/architecture_m1.rs + .github/workflows/ci.yml + scripts/check-boundaries.sh (T-ARC-01~06, T-NFR-COMP-01, T-NFR-MAINT-01)` |
| AC-13 | 06 §3；05 §1-§4 | `T-AC-13`：`core/tests/mcp_e2e_m1.rs (T-MCP-01~10)` |
| AC-14 | 06 §3；05 §4.3 | `T-AC-14`：`core/tests/mcp_e2e_m1.rs (T-MCP-10) + docs/verification/ac-14.md` |
| AC-15 | 06 §3；02 §7/§8；templates/ | `T-AC-15`：`core/tests/crypto_profile_m1.rs + core/tests/proxy_response_m1.rs + core/tests/events_m1.rs + docs/design/templates/*/vectors.json (T-RSP-09/10, T-REC-03/06)` |
