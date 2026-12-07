import { describe, expect, it } from "vitest";
import { renderToStaticMarkup } from "react-dom/server";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { FleetIssue } from "../../bindings/FleetIssue";
import type { FleetIssueCategory } from "../../bindings/FleetIssueCategory";
import type { FleetIssueFix } from "../../bindings/FleetIssueFix";
import { previewFleet } from "../../lib/preview";
import { Attention, Overview } from "./Overview";

function issue(id: string, detail: string, fix: FleetIssueFix | null = null, category: FleetIssueCategory = "inventory"): FleetIssue {
  return { id, detail, title: id, category, machineId: null, runnerKey: null,
    stale: false, muted: false, fix };
}

describe("attention rows", () => {
  it("renders findings with no destination as static content", () => {
    const html = renderToStaticMarkup(<Attention issues={[issue("inventory", "Inventory is invalid"), issue("github", "GitHub unavailable"), issue("tailnet", "Tailscale unavailable")]} />);
    expect(html).toContain("Inventory is invalid");
    expect(html).toContain("GitHub unavailable");
    expect(html).toContain("Tailscale unavailable");
    expect(html).not.toContain("<button");
  });

  it("keeps actionable findings as keyboard accessible buttons", () => {
    const html = renderToStaticMarkup(<Attention issues={[issue("github", "Missing auth", "organizationSignIn"), issue("org", "No organization", "addOrganization")]} />);
    expect(html.match(/<button type="button"/g)).toHaveLength(2);
    expect(html).toContain("Missing auth");
    expect(html).toContain("Add organization");
  });

  it("leaves alerts, history storage and the running change to their own sections", () => {
    const issues = [issue("alert", "Offline", null, "alert"), issue("storage", "Can't save", null, "storage"), issue("operation", "Failed", null, "operation")];
    expect(renderToStaticMarkup(<Attention issues={issues} />)).toBe("");
  });
});

describe("overview workloads", () => {
  it("leads with monitored workloads and omits irrelevant GitHub zero states", () => {
    const view = structuredClone(previewFleet());
    const machine = view.machines[0];
    machine.displayName = "Build mini";
    machine.runners = [];
    machine.ampOrbs = {
      kind: "available",
      asOf: "2026-12-07T02:00:00Z",
      stale: false,
      orbs: [{ id: "amp-primary", cpuPercent: 125.25, memoryUsageBytes: 1024, memoryLimitBytes: 2048 }],
    };
    machine.relayRunner = {
      kind: "active",
      workspace: "engineering",
      asOf: "2026-12-07T02:00:00Z",
      running: 2,
      jobs: [
        { id: "101", repository: "fluent/fleet", workflow: "CI", name: "Build", status: "running", startedAt: null, url: "https://github.com/fluent/fleet/actions/runs/1/job/101" },
        { id: "102", repository: "fluent/fleet", workflow: "CI", name: "Test", status: "running", startedAt: null, url: "https://github.com/fluent/fleet/actions/runs/1/job/102" },
      ],
    };
    view.orgs = [];
    view.machines = [machine];
    view.otherMachines = [];
    view.unmatchedRunners = [];
    view.summary = { ...view.summary, runners: 0, runnersBusy: 0 };
    view.queue.jobs = [];

    const html = renderToStaticMarkup(
      <QueryClientProvider client={new QueryClient()}>
        <Overview view={view} />
      </QueryClientProvider>,
    );

    expect(html.match(/>Workloads</g)).toHaveLength(1);
    expect(html).toContain('<button type="button"');
    expect(html).toContain("Build mini");
    expect(html).toContain("Amp Orbs");
    expect(html).toContain("RelayRunner");
    expect(html).toContain("2 running");
    expect(html).toContain("Open Build on GitHub");
    expect(html).toContain("Open Test on GitHub");
    expect(html).not.toContain("No jobs running");
    expect(html).not.toContain("All 0 idle runners");
    expect(html).not.toContain(">GitHub jobs<");
  });
});
