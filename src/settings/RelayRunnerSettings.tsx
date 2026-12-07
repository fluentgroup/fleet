import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Button, Card, ErrorText } from "../components/ui";
import { commands, isTauri } from "../lib/tauri";

export function RelayRunnerSettings() {
  const cache = useQueryClient();
  const key = ["relayrunner-connected"];
  const status = useQuery({ queryKey: key, queryFn: commands.relayRunnerConnected });
  const change = useMutation({
    mutationFn: (action: "connect" | "disconnect") =>
      action === "connect" ? commands.connectRelayRunner() : commands.disconnectRelayRunner(),
    onSuccess: () => cache.invalidateQueries({ queryKey: key }),
  });
  const pending = change.isPending || status.isPending;
  return (
    <section>
      <h2 className="mb-2 px-1 text-[13px] font-semibold text-ink">Workspace access</h2>
      <Card className="space-y-3 px-4 py-3">
        <p className="text-[12.5px] text-ink">
          {status.data
            ? "Connected. Fleet reads active jobs for the machines in your inventory."
            : "Connect to show active jobs from your RelayRunner workspaces."}
        </p>
        <div className="flex items-center gap-2">
          <Button small disabled={!isTauri || pending} onClick={() => change.mutate("connect")}>
            {change.isPending && change.variables === "connect" ? "Waiting for sign-in…" : status.data ? "Reconnect" : "Connect RelayRunner"}
          </Button>
          {status.data && (
            <Button small disabled={!isTauri || pending} onClick={() => change.mutate("disconnect")}>
              Disconnect
            </Button>
          )}
        </div>
        {(change.error || status.error) && <ErrorText error={change.error ?? status.error} />}
      </Card>
      <p className="mt-2.5 px-1 text-[11.5px] text-ink-3">
        Select the workspaces Fleet can read in your browser. Fleet stores the sign-in in your macOS Keychain.
      </p>
    </section>
  );
}
