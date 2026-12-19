import { Card } from "@/components/ui/card";
import xval from "../../../../testdata/xval/flashsale.json";

const number = new Intl.NumberFormat("en", { maximumFractionDigits: 3 });
const percentage = new Intl.NumberFormat("en", { style: "percent", maximumFractionDigits: 2 });

export function XvalTable() {
  return (
    <>
      <Card className="overflow-x-auto" role="region" aria-label="Tolerance table" tabIndex={0}>
        <table className="w-full">
          <caption className="sr-only">Cross-validation tolerances</caption>
          <thead>
            <tr>
              <th scope="col">Metric</th>
              <th scope="col">Allowed difference</th>
            </tr>
          </thead>
          <tbody>
            {Object.entries(xval.tolerances).map(([metric, { abs, rel }]) => (
              <tr key={metric}>
                <th scope="row" className="text-left font-normal">
                  <code>{metric}</code>
                </th>
                <td>{`max(${number.format(abs)}, ${percentage.format(rel)} × |Exact|)`}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Card>
      <h3>Known differences</h3>
      <Card
        className="overflow-x-auto"
        role="region"
        aria-label="Known differences table"
        tabIndex={0}
      >
        <table className="w-full">
          <caption className="sr-only">Known cross-validation differences</caption>
          <thead>
            <tr>
              <th scope="col">Case and metric</th>
              <th scope="col">Exact</th>
              <th scope="col">Flow</th>
              <th scope="col">Reason</th>
            </tr>
          </thead>
          <tbody>
            {xval.known_gaps.map((gap) => (
              <tr key={`${gap.tier}/${gap.case}/${gap.metric}`}>
                <th scope="row" className="text-left align-top font-normal">
                  <span className="block whitespace-nowrap">
                    {gap.tier} · {gap.case}
                  </span>
                  <code>{gap.metric}</code>
                </th>
                <td className="whitespace-nowrap align-top tabular-nums">
                  {number.format(gap.exact)}
                </td>
                <td className="whitespace-nowrap align-top tabular-nums">
                  {number.format(gap.flow)}
                </td>
                <td className="min-w-60">{gap.reason}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </Card>
    </>
  );
}
