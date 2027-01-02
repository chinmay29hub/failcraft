"use client";

import type { Measurement, Profile } from "@failcraft/schema-ts";
import {
  fmtCount,
  fmtDist,
  fmtDuration,
  PUBLISHED_PROFILE,
  profileSourceLabel,
} from "@failcraft/sim-flashsale-ui";
import { type ChangeEvent, useEffect, useRef, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { NoticeBanner, useWorkspaceTabs } from "@/components/workspace/workspace";
import { useWorkspace } from "@/components/workspace/workspace-provider";
import { readProfileFile } from "@/lib/workspace/profiles";
import {
  deleteProfile,
  listProfiles,
  type ProfileRecord,
  saveProfile,
} from "@/lib/workspace/storage";

const message = (cause: unknown) => (cause instanceof Error ? cause.message : String(cause));

function sourceLink(value: string): string | null {
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : null;
  } catch {
    return null;
  }
}

function Measurements({ rows }: { rows: Measurement[] }) {
  return (
    <div className="overflow-x-auto">
      <table className="w-full text-left text-sm tabular-nums">
        <caption className="sr-only">Calibration measurements</caption>
        <thead className="text-gray-900">
          <tr>
            {["Component", "Metric", "Concurrency", "p50", "p99", "Ops/s"].map((name) => (
              <th className="whitespace-nowrap px-2 py-1 font-medium" scope="col" key={name}>
                {name}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, index) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: imported measurements can repeat and have no row state.
            <tr key={`${row.component}/${row.metric}/${row.concurrency}/${index}`}>
              <td className="px-2 py-1">{row.component}</td>
              <td className="px-2 py-1">{row.metric}</td>
              <td className="px-2 py-1">{fmtCount(row.concurrency)}</td>
              <td className="px-2 py-1">{fmtDuration(row.latency.p50_ns)}</td>
              <td className="px-2 py-1">{fmtDuration(row.latency.p99_ns)}</td>
              <td className="px-2 py-1">{fmtCount(row.ops_per_sec)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function ProfileCard({
  profile,
  onApply,
  onDelete,
  busy,
}: {
  profile: Profile;
  onApply(): void;
  onDelete?: () => void;
  busy: boolean;
}) {
  return (
    <Card role="article" aria-label={profile.name} className="space-y-3 p-4 sm:p-5">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0">
          <h2 className="wrap-anywhere font-semibold text-gray-1000">{profile.name}</h2>
          <p className="mt-1 text-sm text-gray-900">{profileSourceLabel(profile)}</p>
        </div>
        <Badge>{profile.source}</Badge>
      </div>
      <details className="space-y-3 text-sm">
        <summary className="cursor-pointer font-medium text-gray-1000">Profile details</summary>
        {profile.components.map((pg) => (
          <div className="space-y-2" key={pg.kind}>
            <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1">
              {pg.stmt_time != null && (
                <>
                  <dt className="text-gray-900">Statement time</dt>
                  <dd>{fmtDist(pg.stmt_time)}</dd>
                </>
              )}
              {pg.commit_time != null && (
                <>
                  <dt className="text-gray-900">Commit time</dt>
                  <dd>{fmtDist(pg.commit_time)}</dd>
                </>
              )}
              {pg.cpu_cores_cap != null && (
                <>
                  <dt className="text-gray-900">CPU cores cap</dt>
                  <dd>{pg.cpu_cores_cap}</dd>
                </>
              )}
            </dl>
            {pg.method && <p className="text-gray-900">{pg.method}</p>}
            {pg.sources?.length ? (
              <ul className="list-disc space-y-1 pl-5">
                {pg.sources.map((source, index) => {
                  const href = sourceLink(source.url);
                  return (
                    // biome-ignore lint/suspicious/noArrayIndexKey: imported sources can repeat and have no item state.
                    <li key={`${source.title}/${index}`}>
                      {href ? (
                        <a className="text-accent underline" href={href}>
                          {source.title}
                        </a>
                      ) : (
                        source.title
                      )}
                    </li>
                  );
                })}
              </ul>
            ) : null}
          </div>
        ))}
        {profile.measurements?.length ? <Measurements rows={profile.measurements} /> : null}
      </details>
      <div className="flex flex-wrap gap-2">
        <Button size="sm" onClick={onApply}>
          Apply to design
        </Button>
        {onDelete && (
          <Button
            size="sm"
            variant="outline"
            className="text-red hover:bg-red-bg"
            disabled={busy}
            onClick={onDelete}
          >
            Delete
          </Button>
        )}
      </div>
    </Card>
  );
}

export default function CalibrationTab() {
  const input = useRef<HTMLInputElement>(null);
  const applyProfile = useWorkspace((s) => s.applyProfile);
  const { setTab } = useWorkspaceTabs();
  const [profiles, setProfiles] = useState<ProfileRecord[]>([]);
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    listProfiles()
      .then(setProfiles, (cause) => setError(message(cause)))
      .finally(() => setBusy(false));
  }, []);

  async function updateProfiles(edit: () => Promise<void>) {
    setError(null);
    setBusy(true);
    try {
      await edit();
      setProfiles(await listProfiles());
    } catch (cause) {
      setError(message(cause));
    } finally {
      setBusy(false);
    }
  }

  function importProfile(event: ChangeEvent<HTMLInputElement>) {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = "";
    if (!file) return;
    void updateProfiles(async () => {
      const profile = await readProfileFile(file);
      await saveProfile({ id: profile.id, profile, importedAt: Date.now() });
    });
  }

  return (
    <section className="mx-auto flex max-w-[960px] flex-col gap-4">
      <div className="space-y-2">
        <h1 tabIndex={-1} className="text-xl font-semibold tracking-[-0.4px]">
          Calibration
        </h1>
        <p className="max-w-[720px] text-sm text-gray-900">
          Create a profile with <code>failcraft calibrate</code> on your local stack, then import it
          here. Applying a profile updates the design’s Postgres settings, which travel with the
          share link.
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-3">
        <Button variant="outline" disabled={busy} onClick={() => input.current?.click()}>
          Import profile
        </Button>
        <input
          ref={input}
          type="file"
          className="sr-only"
          accept=".json,application/json"
          aria-label="Profile file"
          tabIndex={-1}
          disabled={busy}
          onChange={importProfile}
        />
        {error && (
          <p role="alert" className="text-sm text-red">
            {error}
          </p>
        )}
      </div>
      <NoticeBanner />
      <ProfileCard
        profile={PUBLISHED_PROFILE}
        busy={busy}
        onApply={() => applyProfile(PUBLISHED_PROFILE)}
      />
      {profiles.map(({ id, profile }) => (
        <ProfileCard
          key={id}
          profile={profile}
          busy={busy}
          onApply={() => applyProfile(profile)}
          onDelete={() => void updateProfiles(() => deleteProfile(id))}
        />
      ))}
      <div className="space-y-2">
        <p className="text-sm text-gray-900">
          Import a real run in Runs to see its predicted and measured results.
        </p>
        <div className="flex flex-wrap gap-2">
          <Button asChild variant="outline">
            <a href="/docs/run-locally/">Run locally</a>
          </Button>
          <Button variant="outline" onClick={() => setTab("runs")}>
            Open Runs
          </Button>
        </div>
      </div>
    </section>
  );
}
