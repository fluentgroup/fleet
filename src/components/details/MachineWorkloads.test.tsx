import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { AmpOrbsView } from "../../bindings/AmpOrbsView";
import type { RelayRunnerView } from "../../bindings/RelayRunnerView";
import { MachineWorkloads } from "./MachineWorkloads";

const asOf = "2026-12-07T02:00:00Z";

describe("machine workloads", () => {
  it("renders multicore Amp CPU and memory without inventing omitted metrics", () => {
    const ampOrbs: AmpOrbsView = {
      kind: "available",
      asOf,
      stale: false,
      orbs: [
        { id: "amp-primary", cpuPercent: 250, memoryUsageBytes: 536_870_912, memoryLimitBytes: 1_073_741_824 },
        { id: "amp-primary-tools", cpuPercent: null, memoryUsageBytes: 0, memoryLimitBytes: null },
      ],
    };

    const html = renderToStaticMarkup(<MachineWorkloads machine={{ ampOrbs }} />);

    expect(html).toContain("2 running");
    expect(html).toContain("amp-primary-tools");
    expect(html).toContain("250%");
    expect(html).toContain("512 MiB / 1 GiB");
    expect(html).toContain("0 B used");
    expect(html).toContain("Unavailable");
  });

  it("distinguishes an empty sample, unsupported collector and command error", () => {
    const empty = renderToStaticMarkup(
      <MachineWorkloads machine={{ ampOrbs: { kind: "available", asOf, stale: false, orbs: [] } }} />,
    );
    const unsupported = renderToStaticMarkup(
      <MachineWorkloads machine={{ ampOrbs: { kind: "unsupported", asOf, stale: false } }} />,
    );
    const failed = renderToStaticMarkup(
      <MachineWorkloads machine={{ ampOrbs: { kind: "error", asOf, stale: false, detail: "Stats failed." } }} />,
    );

    expect(empty).toContain("No running Amp orbs.");
    expect(empty).toContain("0 running");
    expect(unsupported).toContain("statistics are unavailable");
    expect(unsupported).toContain("Current status incomplete");
    expect(unsupported).not.toContain("0 running");
    expect(failed).toContain("Stats failed.");
    expect(failed).toContain("Current status incomplete");
  });

  it("marks old Amp data and shows concurrent RelayRunner jobs", () => {
    const ampOrbs: AmpOrbsView = {
      kind: "available",
      asOf,
      stale: true,
      orbs: [{ id: "amp-old", cpuPercent: 2, memoryUsageBytes: 1024, memoryLimitBytes: 2048 }],
    };
    const relayRunner: RelayRunnerView = {
      kind: "active",
      workspace: "engineering",
      asOf,
      running: 2,
      jobs: [
        {
          id: "job-1",
          repository: "fluent/fleet",
          workflow: "CI",
          name: "Verify (matrix)",
          status: "running",
          startedAt: "2026-12-07T01:59:00Z",
          url: "https://github.com/fluent/fleet/actions/runs/1/job/1",
        },
        {
          id: "job-2",
          repository: "fluent/fleet",
          workflow: "CI",
          name: "Verify (matrix)",
          status: "assigned",
          startedAt: null,
          url: "https://github.com/fluent/fleet/actions/runs/1/job/2",
        },
      ],
    };

    const html = renderToStaticMarkup(
      <QueryClientProvider client={new QueryClient()}>
        <MachineWorkloads machine={{ ampOrbs, relayRunner }} />
      </QueryClientProvider>,
    );

    expect(html).toContain("Last read");
    expect(html).toContain("Stale sample");
    expect(html).toContain("RelayRunner");
    expect(html).toContain("engineering");
    expect(html.match(/Verify \(matrix\)/g)).toHaveLength(4);
    expect(html).toContain("Open Verify (matrix) on GitHub");
    expect(html).toContain("At least 2 running");
    expect(html).not.toContain(">3 running<");
  });

  it("keeps a positive RelayRunner count when job details lag", () => {
    const relayRunner: RelayRunnerView = {
      kind: "active",
      workspace: "engineering",
      asOf,
      running: 3,
      jobs: [],
    };

    const html = renderToStaticMarkup(<MachineWorkloads machine={{ ampOrbs: null, relayRunner }} />);

    expect(html).toContain("3 running");
    expect(html).toContain("Details unavailable for 3 running jobs.");
    expect(html).not.toContain("Idle");
    expect(html).not.toContain("0 running");
  });

  it("distinguishes pending, idle and unavailable RelayRunner machines", () => {
    const pending = renderToStaticMarkup(
      <MachineWorkloads machine={{ ampOrbs: null, relayRunner: { kind: "pending", workspace: "engineering" } }} />,
    );
    const idle = renderToStaticMarkup(
      <MachineWorkloads machine={{ ampOrbs: null, relayRunner: { kind: "idle", workspace: "engineering", asOf } }} />,
    );
    const unavailable = renderToStaticMarkup(
      <MachineWorkloads machine={{
        ampOrbs: null,
        relayRunner: { kind: "unavailable", workspace: "engineering", asOf, detail: "RelayRunner API unavailable." },
      }} />,
    );

    expect(pending).toContain("Pending");
    expect(pending).toContain("Waiting for the first RelayRunner check.");
    expect(pending).toContain("Current status incomplete");
    expect(idle).toContain("Idle");
    expect(idle).toContain("No active RelayRunner jobs.");
    expect(idle).toContain("0 running");
    expect(unavailable).toContain("Unavailable");
    expect(unavailable).toContain("RelayRunner API unavailable.");
    expect(unavailable).toContain("Current status incomplete");
  });

  it("renders nothing before either workload source has a result", () => {
    expect(renderToStaticMarkup(<MachineWorkloads machine={{ ampOrbs: null }} />)).toBe("");
  });
});
