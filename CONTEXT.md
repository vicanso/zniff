# zniff

A desktop and web HTTP(S) traffic inspection and interception tool for capturing, inspecting, and modifying network flows.

## Traffic Extensions

**Script**:
A user-authored extension unit that implements one or more traffic processing roles.
_Avoid_: Script hook, hook file, 勾子, 脚本勾子

**Interceptor**:
A role that actively modifies live requests or responses while traffic is in transit.
_Avoid_: Mutate hook, request/response hook

**Inspector**:
A read-only role that decodes, analyzes, or presents structured views of captured traffic without altering the wire payload.
_Avoid_: Preview hook, decoder hook, 预览钩子

**Action**:
An on-demand role invoked manually by a user or automation against captured traffic to produce an analysis result.
_Avoid_: Run hook, onRun 钩子

**Webhook**:
A rule-bound external loopback HTTP callback invoked to modify live requests or responses.
_Avoid_: HTTP hook, loopback hook, hook rule

