import type { Prediction, ProfileRef } from "@failcraft/schema-ts";
import { fmtAccuracy, fmtMetricValue, MODE_LABEL, metricLabel } from "@failcraft/sim-flashsale-ui";
import { Badge } from "@/components/ui/badge";

const TITLE = "Predicted vs measured";
const TH = "px-3 py-2 text-left font-medium text-gray-900";
const NUMBER = "px-3 py-2 text-right font-mono tabular-nums whitespace-nowrap";

function Accuracy({ value }: { value: number }) {
  const width = Math.max(0, Math.min(100, value * 100));
  return (
    <span className="inline-flex items-center gap-2">
      {fmtAccuracy(value)}
      <span aria-hidden="true" className="h-1.5 w-12 overflow-hidden rounded-full bg-gray-300">
        <span className="block h-full rounded-full bg-accent" style={{ width: `${width}%` }} />
      </span>
    </span>
  );
}

export function PredictionTable({
  profile,
  predictions,
}: {
  profile?: ProfileRef;
  predictions: Prediction[];
}) {
  const models = ["exact", "flow"].flatMap((engine) => {
    const p = predictions.find((candidate) => candidate.engine === engine);
    return p ? [{ engine: p.engine, metrics: new Map(p.metrics.map((m) => [m.metric, m])) }] : [];
  });
  if (models.length === 0) {
    return (
      <p data-testid="prediction-table" className="text-sm text-gray-900">
        This run file has no prediction.
      </p>
    );
  }
  const names = new Set(models.flatMap((model) => [...model.metrics.keys()]));

  return (
    <section data-testid="prediction-table" className="min-w-0 space-y-3">
      <div className="flex flex-wrap gap-2">
        <Badge>{MODE_LABEL.real}</Badge>
        {models.map(({ engine }) => (
          <Badge key={engine}>{MODE_LABEL[engine]}</Badge>
        ))}
      </div>
      {profile && (
        <p className="wrap-anywhere text-sm text-gray-900">
          Profile: {profile.name} ·{" "}
          {profile.source === "published" ? "published defaults" : "calibrated"}
        </p>
      )}
      {/* biome-ignore lint/a11y/noNoninteractiveTabindex: Keyboard users need to scroll the table on narrow screens. */}
      <section aria-label={TITLE} tabIndex={0} className="overflow-x-auto">
        <table className="w-full text-sm">
          <caption className="pb-2 text-left font-semibold text-gray-1000">{TITLE}</caption>
          <thead className="border-b border-gray-400">
            <tr>
              <th className={TH} scope="col">
                Metric
              </th>
              {models.map(({ engine }) => (
                <th className={TH} scope="col" key={engine}>
                  Predicted ({engine})
                </th>
              ))}
              <th className={TH} scope="col">
                Measured
              </th>
              {models.map(({ engine }) => (
                <th className={TH} scope="col" key={engine}>
                  Accuracy ({engine})
                </th>
              ))}
            </tr>
          </thead>
          <tbody className="divide-y divide-gray-300">
            {[...names].map((metric) => {
              const values = models.map(({ engine, metrics }) => ({
                engine,
                value: metrics.get(metric),
              }));
              const measured =
                values.find(({ value }) => value !== undefined)?.value?.measured ?? 0;
              return (
                <tr key={metric}>
                  <th scope="row" className="px-3 py-2 text-left font-medium">
                    {metricLabel(metric)}
                  </th>
                  {values.map(({ engine, value }) => (
                    <td className={NUMBER} key={engine}>
                      {value ? fmtMetricValue(metric, value.predicted) : "—"}
                    </td>
                  ))}
                  <td className={NUMBER}>{fmtMetricValue(metric, measured)}</td>
                  {values.map(({ engine, value }) => (
                    <td className={NUMBER} key={engine}>
                      {value ? <Accuracy value={value.accuracy} /> : "—"}
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      </section>
      <p className="text-xs text-gray-900">
        Accuracy = 1 − |predicted − measured| ÷ the larger magnitude. Accuracy is tracked separately
        from correctness checks.
      </p>
    </section>
  );
}
