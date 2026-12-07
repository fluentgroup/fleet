import type { ReactNode } from "react";
import type { AmpOrbStats } from "../../bindings/AmpOrbStats";
import type { AmpOrbsView } from "../../bindings/AmpOrbsView";
import type { RelayRunnerView } from "../../bindings/RelayRunnerView";
import { Card, Elapsed, EmptyLine, Pill, TimeAgo } from "../ui";
import { Icon } from "../icons";
import { GitHubLink } from "./shared";

export interface MachineWorkloadFields {
  ampOrbs: AmpOrbsView | null;
  relayRunner?: RelayRunnerView | null;
}

export function MachineWorkloads({ machine, showHeading = true }: { machine: MachineWorkloadFields; showHeading?: boolean }) {
  const amp = machine.ampOrbs;
  const relay = machine.relayRunner ?? null;
  if (!amp && !relay) return null;

  const ampIsCurrent = amp?.kind === "available" && !amp.stale;
  const relayIsCurrent = relay?.kind === "active" || relay?.kind === "idle";
  const count = (ampIsCurrent ? amp.orbs.length : 0) + (relay?.kind === "active" ? relay.running : 0);
  const incomplete = (amp != null && !ampIsCurrent) || (relay != null && !relayIsCurrent);
  const summary = incomplete
    ? count > 0 ? `At least ${count} running` : "Current status incomplete"
    : `${count} running`;
  return (
    <section className={`${showHeading ? "mt-5" : ""} min-w-0`}>
      {showHeading && (
        <div className="mb-2.5 flex items-center gap-2">
          <h2 className="text-[14px] font-semibold text-ink">Workloads</h2>
          <span className="text-[12px] text-ink-3 tabular">{summary}</span>
        </div>
      )}
      <div className="grid grid-cols-1 items-start gap-3 min-[1120px]:grid-cols-2">
        {amp && <AmpWorkloads view={amp} />}
        {relay && <RelayWorkloads view={relay} />}
      </div>
    </section>
  );
}

function AmpWorkloads({ view }: { view: AmpOrbsView }) {
  const count = view.kind === "available" ? view.orbs.length : 0;
  return (
    <Card className="overflow-hidden">
      <WorkloadHeader
        title="Amp Orbs"
        detail={<>{view.stale ? "Last read" : "Sampled"} <TimeAgo iso={view.asOf} /></>}
        pill={
          view.kind === "error"
            ? <Pill tone="bad">Error</Pill>
            : view.kind === "unsupported"
              ? <Pill tone="muted">Unavailable</Pill>
              : view.stale
                ? <Pill tone="warn">Stale sample</Pill>
                : <Pill tone={count ? "busy" : "muted"}>{count ? `${count} running` : "None running"}</Pill>
        }
      />
      {view.kind === "error" ? (
        <EmptyLine>{view.detail}</EmptyLine>
      ) : view.kind === "unsupported" ? (
        <EmptyLine>Apple container statistics are unavailable on this machine.</EmptyLine>
      ) : view.orbs.length === 0 ? (
        <EmptyLine>{view.stale ? "No Amp orbs in the last sample." : "No running Amp orbs."}</EmptyLine>
      ) : (
        <div className={view.stale ? "opacity-55" : ""}>
          <div className="grid grid-cols-[minmax(0,1fr)_70px] gap-x-3 border-b border-line px-3.5 py-1.5 text-[10.5px] font-medium tracking-wide text-ink-3 uppercase sm:grid-cols-[minmax(0,1fr)_70px_150px]">
            <span>Orb</span>
            <span className="text-right">CPU</span>
            <span className="hidden text-right sm:block">Memory</span>
          </div>
          <div className="divide-y divide-line">
            {view.orbs.map((orb) => <AmpOrbRow key={orb.id} orb={orb} />)}
          </div>
        </div>
      )}
    </Card>
  );
}

const decimal = new Intl.NumberFormat(undefined, { maximumFractionDigits: 2 });

function memorySize(bytes: number): string {
  if (bytes >= 1024 ** 3) return `${decimal.format(bytes / 1024 ** 3)} GiB`;
  if (bytes >= 1024 ** 2) return `${decimal.format(bytes / 1024 ** 2)} MiB`;
  if (bytes >= 1024) return `${decimal.format(bytes / 1024)} KiB`;
  return `${bytes} B`;
}

function AmpOrbRow({ orb }: { orb: AmpOrbStats }) {
  const memory = orb.memoryUsageBytes == null
    ? orb.memoryLimitBytes == null ? "Unavailable" : `Usage unavailable / ${memorySize(orb.memoryLimitBytes)}`
    : orb.memoryLimitBytes == null
      ? `${memorySize(orb.memoryUsageBytes)} used`
      : `${memorySize(orb.memoryUsageBytes)} / ${memorySize(orb.memoryLimitBytes)}`;
  return (
    <div className="grid grid-cols-[minmax(0,1fr)_70px] gap-x-3 gap-y-1 px-3.5 py-2.5 sm:grid-cols-[minmax(0,1fr)_70px_150px]">
      <span className="truncate font-mono text-[12px] font-medium text-ink selectable" title={orb.id}>{orb.id}</span>
      <span className="text-right text-[12px] text-ink-2 tabular">{orb.cpuPercent == null ? "Unavailable" : `${decimal.format(orb.cpuPercent)}%`}</span>
      <span className="col-span-2 truncate text-[11.5px] text-ink-3 tabular sm:col-span-1 sm:text-right" title={memory}>{memory}</span>
    </div>
  );
}

function RelayWorkloads({ view }: { view: RelayRunnerView }) {
  const detail = view.kind === "pending"
    ? "Awaiting first check"
    : view.kind === "unavailable"
      ? view.asOf ? <>Last read <TimeAgo iso={view.asOf} /></> : "No successful check"
      : <>Checked <TimeAgo iso={view.asOf} /></>;
  const pill = view.kind === "pending"
    ? <Pill tone="muted">Pending</Pill>
    : view.kind === "idle"
      ? <Pill tone="ok">Idle</Pill>
      : view.kind === "unavailable"
        ? <Pill tone="warn">Unavailable</Pill>
        : <Pill tone="busy">{view.running} running</Pill>;
  return (
    <Card className="overflow-hidden">
      <WorkloadHeader title="RelayRunner" detail={<span title={`Workspace ${view.workspace}`}>{detail}</span>} pill={pill} />
      {view.kind === "pending" ? (
        <EmptyLine>Waiting for the first RelayRunner check.</EmptyLine>
      ) : view.kind === "idle" ? (
        <EmptyLine>No active RelayRunner jobs.</EmptyLine>
      ) : view.kind === "unavailable" ? (
        <EmptyLine>{view.detail}</EmptyLine>
      ) : (
        <>
          <div className="divide-y divide-line">
            {view.jobs.map((job) => (
              <div key={job.id} className="flex min-w-0 items-center gap-3 px-3.5 py-2.5">
                <div className="min-w-0 flex-1">
                  {job.url ? (
                    <GitHubLink
                      url={job.url}
                      label={`Open ${job.name ?? job.workflow ?? "RelayRunner job"} on GitHub`}
                      className="inline-flex max-w-full items-center gap-1 text-left text-[12.5px] font-medium text-ink hover:underline"
                    >
                      <span className="truncate">{job.name ?? job.workflow ?? "Active job"}</span>
                      <Icon name="external" size={10} />
                    </GitHubLink>
                  ) : (
                    <div className="truncate text-[12.5px] font-medium text-ink selectable">{job.name ?? job.workflow ?? "Active job"}</div>
                  )}
                  <div className="mt-0.5 truncate font-mono text-[11px] text-ink-3 selectable">
                    {[job.workflow, job.repository].filter(Boolean).join(" · ") || "Job details unavailable"}
                  </div>
                </div>
                <span className="shrink-0 text-[11.5px] text-ink-2">{job.status === "in_progress" ? "Running" : job.status}</span>
                {job.startedAt && <span className="shrink-0 font-mono text-[11.5px] text-busy tabular"><Elapsed since={job.startedAt} /></span>}
              </div>
            ))}
          </div>
          {view.jobs.length < view.running && (
            <EmptyLine>
              Details unavailable for {view.running - view.jobs.length} running {view.running - view.jobs.length === 1 ? "job" : "jobs"}.
            </EmptyLine>
          )}
        </>
      )}
    </Card>
  );
}

function WorkloadHeader({ title, detail, pill }: { title: string; detail: ReactNode; pill: ReactNode }) {
  return (
    <div className="flex min-w-0 items-center gap-2 border-b border-line px-3.5 py-2.5">
      <div className="min-w-0 flex-1">
        <div className="text-[12.5px] font-semibold text-ink">{title}</div>
        <div className="mt-0.5 truncate text-[11.5px] text-ink-3">{detail}</div>
      </div>
      {pill}
    </div>
  );
}
