import { fireEvent, render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { BarChart } from "@/components/charts/bar-chart";
import { Heatmap } from "@/components/charts/heatmap";
import { LineChart } from "@/components/charts/line-chart";

test("LineChart draws one path with a gap at null values", () => {
  render(
    <LineChart
      title="Oversold units by replicas"
      xLabel="Replicas"
      yLabel="Units"
      points={[
        { x: 1, y: 4 },
        { x: 2, y: null },
        { x: 3, y: 2 },
        { x: 4, y: 0 },
      ]}
      formatX={String}
      formatY={String}
      markers
    />,
  );
  const d = document.querySelector("[data-series]")?.getAttribute("d") ?? "";
  expect(d.match(/M/g)).toHaveLength(2);
  expect(document.querySelectorAll("circle")).toHaveLength(3);
  expect(screen.getByRole("img", { name: "Oversold units by replicas" })).toBeInTheDocument();
});

test("LineChart shows a tooltip on hover with formatted x and y", () => {
  render(
    <LineChart
      title="t"
      xLabel="x"
      yLabel="y"
      points={[
        { x: 1, y: 4 },
        { x: 2, y: 9 },
      ]}
      formatX={(v) => `${v} replicas`}
      formatY={(v) => `${v} units`}
    />,
  );
  fireEvent.pointerEnter(document.querySelectorAll("[data-hit]")[1]);
  expect(screen.getByRole("tooltip")).toHaveTextContent("2 replicas · 9 units");
  fireEvent.pointerLeave(document.querySelectorAll("[data-hit]")[1]);
  expect(screen.queryByRole("tooltip")).toBeNull();
});

test("LineChart tooltip says no result for a null point", () => {
  render(
    <LineChart
      title="t"
      xLabel="x"
      yLabel="y"
      points={[
        { x: 1, y: 4 },
        { x: 2, y: null },
      ]}
      formatX={String}
      formatY={String}
    />,
  );
  fireEvent.pointerEnter(document.querySelectorAll("[data-hit]")[1]);
  expect(screen.getByRole("tooltip")).toHaveTextContent("2 · — no result");
});

test("BarChart draws one bar per category and marks missing values", () => {
  render(
    <BarChart
      title="t"
      xLabel="x"
      yLabel="y"
      formatY={String}
      bars={[
        { label: "Read committed", value: 3 },
        { label: "Serializable", value: null },
      ]}
    />,
  );
  expect(document.querySelectorAll("[data-bar]")).toHaveLength(1);
  expect(screen.getByText("—")).toBeInTheDocument();
  fireEvent.pointerEnter(document.querySelectorAll("[data-hit]")[0]);
  expect(screen.getByRole("tooltip")).toHaveTextContent("Read committed · 3");
});

test("Heatmap colours cells by sequential step and prints values", () => {
  render(
    <Heatmap
      title="t"
      xLabel="x"
      yLabel="y"
      cols={["a", "b"]}
      rows={["r1", "r2"]}
      cells={[
        [0, 35],
        [70, null],
      ]}
      format={String}
    />,
  );
  const fills = [...document.querySelectorAll("[data-cell]")].map((c) => c.getAttribute("fill"));
  expect(fills).toEqual(["var(--seq-1)", "var(--seq-4)", "var(--seq-7)", "var(--gray-200)"]);
  expect(screen.getByText("35")).toBeInTheDocument();
  fireEvent.pointerEnter(document.querySelectorAll("[data-cell]")[1]);
  expect(screen.getByRole("tooltip")).toHaveTextContent("r1 · b · 35");
});

test("ChartFrame keeps SVG readable via horizontal scroll on narrow screens", () => {
  render(
    <LineChart
      title="Latency over time"
      xLabel="Time"
      yLabel="ms"
      points={[
        { x: 0, y: 10 },
        { x: 1, y: 20 },
      ]}
      formatX={String}
      formatY={String}
    />,
  );
  const svg = screen.getByRole("img", { name: "Latency over time" });
  const inner = svg.parentElement;
  const scroller = inner?.parentElement;
  const figure = scroller?.parentElement;
  expect(svg).toHaveAttribute("viewBox", "0 0 640 260");
  expect(inner).toHaveClass("min-w-[640px]", "sm:min-w-0");
  expect(scroller).toHaveClass("overflow-x-auto", "sm:overflow-visible");
  expect(figure).toHaveClass("min-w-0");
});
