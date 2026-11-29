# Dispatch Arena

> **One-line idea:** A live, map-based food-delivery simulator where users can see restaurants, customers, orders, and delivery riders, then compare ways to assign and route riders.

## 1. Explain it like I'm new to the idea

Imagine it is 8 PM on a rainy Friday. Many people in a city order dinner at the same time.

Restaurants are preparing food. Some delivery riders are close to the restaurants; others are far away. A few roads are slow because of rain and traffic. The delivery platform must decide:

- Which rider should pick up each order?
- Should one rider carry two nearby orders?
- Is it better to send a rider who is close to the restaurant or one who can finish the delivery sooner?
- What should happen when there are more orders than available riders?

Dispatch Arena creates a pretend city and simulates this situation. The user watches riders move on a map, orders appear, and deliveries get assigned. They can change the assignment strategy, replay the same dinner rush, and compare the outcomes.

**It is like a city traffic-management game, focused on the decisions behind a food-delivery app.**

## 2. The problem it helps people understand

Food delivery is a moving coordination problem. The platform must balance customers, restaurants, riders, distance, traffic, preparation time, and delivery deadlines.

A simple rule such as “give the order to the nearest rider” may not always produce the fastest delivery. A rider may be near the restaurant but travelling in the wrong direction. Another rider may be slightly farther away but already finishing a nearby delivery. A restaurant may not have the food ready yet.

Dispatch Arena makes these choices visible and lets users compare different dispatch strategies under the same conditions.

## 3. A simple example

Create a small virtual neighbourhood:

| Setting | Example value |
|---|---:|
| Restaurants | 6 |
| Delivery riders | 30 |
| Customers | 100 |
| Simulation period | 60 virtual minutes |
| Special condition | Rain begins halfway through |

At dinner time, orders appear at different restaurants and customer locations.

The user runs **Strategy A: nearest available rider**. Riders are assigned to the nearest restaurant based on the model's distance or travel-time estimate.

Then the user runs **Strategy B: best predicted delivery time**. The platform considers restaurant preparation time, rider location, route travel time, and the customer's location.

A third strategy could try to **batch two compatible orders** for one rider. It should only do so when the detour and food-waiting time remain acceptable.

The user compares the number of orders delivered on time, average delivery time, restaurant waiting time, rider workload, distance travelled, and cancellations.

## 4. What exists in the virtual city

### Customers

- Have a location.
- Place an order from a restaurant.
- Have an estimated delivery time and may cancel after a configured wait.

### Restaurants

- Have a location.
- Receive orders.
- Prepare each order in a configurable amount of time.
- May become busy, pause new orders, or temporarily go offline.

### Delivery riders

- Have a current location and availability status.
- Can travel to a restaurant, wait for food, pick it up, and travel to a customer.
- Have a carrying capacity, such as one or two orders.
- Become available again after delivery or a failed/cancelled assignment.

### Orders

- Have a restaurant, customer, order time, preparation duration, and delivery deadline.
- Move through states such as placed, accepted, preparing, ready, rider assigned, picked up, delivered, or cancelled.

### City conditions

- Roads or map paths.
- Simulated travel speeds and traffic levels.
- Optional weather effects that change travel speed.
- Zones with different demand and rider supply.

## 5. Dispatch strategies users can compare

Start with simple strategies whose behaviour is easy to explain:

1. **Nearest rider:** choose the available rider closest to the restaurant.
2. **Best estimated arrival:** choose the rider expected to complete the delivery earliest, considering travel to the restaurant, food readiness, and travel to the customer.
3. **Zone balancing:** avoid sending every rider into one busy area; consider rider supply and pending orders in nearby zones.
4. **Order batching:** allow one rider to carry more than one order when restaurants, destinations, timing, and capacity make the combination reasonable.

Do not claim that one strategy is universally best. Different city layouts, traffic conditions, restaurant preparation times, and order patterns can produce different results.

## 6. Problems the user can introduce

- Sudden dinner rush: orders increase sharply for a short time.
- Rain: travel speeds fall in selected areas.
- Traffic jam: a road or neighbourhood becomes slower.
- Restaurant delay: food takes longer to prepare.
- Restaurant outage: one restaurant stops accepting orders.
- Rider shortage: a percentage of riders go offline.
- Demand imbalance: one neighbourhood receives many orders while another has idle riders.
- Customer patience: customers cancel if the delivery takes too long.

The simulation should show how each disruption affects the city and the delivery results.

## 7. What the user sees

The central screen should be a map with animated, understandable activity:

- Restaurant markers.
- Customer/order markers.
- Rider markers moving along routes.
- Lines showing assigned routes.
- Order status and estimated delivery time.
- Busy zones and disruptions, such as rain or road closures.

Alongside the map, show a dashboard with:

- Orders placed, accepted, delivered, and cancelled.
- On-time delivery percentage.
- Average order-to-door time.
- Rider travel time and idle time.
- Restaurant waiting time before pickup.
- Rider utilisation.
- Total distance travelled.
- Orders per rider.
- Estimated delivery cost per order, if the model includes a transparent cost formula.

Use a timeline or event feed to explain important decisions, such as **“Rider 12 was assigned because their predicted arrival time was 4 minutes lower.”**

## 8. The main product experience

1. Choose a city or a small sample map.
2. Add restaurants, customers, and riders, or load a preset scenario.
3. Choose a dispatch strategy.
4. Press **Start dinner rush**.
5. Watch orders appear and riders move to restaurants and customers.
6. Introduce rain, a traffic jam, or a rider shortage.
7. Pause and inspect delayed orders or poor assignments.
8. Replay the same conditions with a different strategy.
9. Compare the results and inspect individual order journeys.

The most compelling demo is a visible before-and-after: the same dinner rush under two different dispatch strategies.

## 9. Suggested first version (MVP)

Start with a compact map and a working order lifecycle:

- One small neighbourhood map.
- A handful of restaurants and customer locations.
- A configurable group of riders.
- Orders with preparation times and delivery deadlines.
- A simple route/time model.
- Two strategies: nearest rider and best predicted delivery time.
- One disruption: rain or a sudden demand spike.
- Animated map, event feed, and delivery metrics.
- Replay and side-by-side comparison.

Do not begin by trying to reproduce all of Mumbai or the full complexity of an actual food-delivery company. A small, believable simulation that clearly explains its decisions is a stronger first release.

## 10. Possible technical approach

These are implementation options, not required choices:

- **Simulation engine:** Python with a discrete-event model for order events, restaurant preparation, rider movement, assignment, pickup, delivery, and cancellation. SimPy is one possible event-simulation library. See [SimPy basics](https://simpy.readthedocs.io/en/stable/topical_guides/simpy_basics.html).
- **Map display:** a React map library such as MapLibre GL JS or Leaflet, using an appropriate map-tile provider and its usage terms.
- **Road routing:** begin with a small, simplified road graph or precomputed routes. Later, Open Source Routing Machine (OSRM) can provide routes and travel-distance/time matrices using OpenStreetMap road data. See the [OSRM API documentation](https://project-osrm.org/docs/v26.5.0/index.html).
- **Assignment optimisation:** begin with understandable heuristic rules. Later, Google OR-Tools can help explore vehicle-routing problems with constraints such as vehicle capacity and time windows. See [Google OR-Tools: Vehicle Routing Problem](https://developers.google.com/optimization/routing/vrp).
- **Backend API:** FastAPI or another backend for starting, pausing, and replaying simulations.
- **Live updates:** WebSockets or server-sent events to stream rider positions, order state changes, and metrics.
- **Persistence:** PostgreSQL for scenarios and results. Redis is optional for live coordination or caching.

The map and simulation need to agree on one coordinate system and one definition of travel time. For the MVP, it is acceptable to use a simplified travel model, as long as the UI labels it clearly and does not imply live traffic accuracy.

## 11. Important domain concepts

- **Dispatch:** deciding which rider should handle an order.
- **ETA (estimated time of arrival):** predicted time until a rider or order reaches a destination.
- **Pickup time:** time needed for the rider to reach the restaurant and collect the food.
- **Preparation time:** time the restaurant needs before an order is ready.
- **Route:** the path a rider takes through the road network.
- **Vehicle routing problem:** the challenge of assigning destinations to vehicles and choosing routes while meeting constraints.
- **Time window:** a time range in which a pickup or delivery should happen.
- **Batching:** combining more than one order into a rider's trip when the orders are compatible.
- **Rider utilisation:** the share of time a rider is busy with assigned work.
- **Demand-supply imbalance:** an area has more orders than available riders, while another area may have idle riders.

## 12. What this project is not

- It is not a real food-ordering application.
- It does not connect to Zomato, Swiggy, restaurant accounts, or actual delivery riders.
- It does not track real people or their locations.
- It is not a live traffic product. Weather and congestion are simulated unless a later version explicitly integrates real data.
- It is not the same as Commerce Reality Lab: Dispatch Arena focuses deeply on rider assignment, routes, and minute-by-minute delivery operations.

## 13. How to describe it in one sentence

**Dispatch Arena is a map-based simulator that shows how a food-delivery platform assigns riders and handles orders when demand, traffic, restaurant delays, or rider availability change.**

## 14. References for implementation research

- [SimPy documentation: simulation events and processes](https://simpy.readthedocs.io/en/stable/topical_guides/simpy_basics.html)
- [OSRM API: routing and travel-time/distance tables](https://project-osrm.org/docs/v26.5.0/index.html)
- [Google OR-Tools: vehicle routing and constraints](https://developers.google.com/optimization/routing/vrp)

---

## AI handoff summary

Build **Dispatch Arena**, a visual simulator for the last-mile food-delivery process. The central question is: **How should a platform assign riders and deliver food efficiently when orders, restaurant preparation, traffic, weather, and rider availability keep changing?** The map is the centrepiece, but every visible movement must be driven by a coherent simulation model. Start with a small map, a few restaurants, riders, orders, two dispatch strategies, and one disruption. Be transparent about simplified routes and simulated traffic; do not claim live-city accuracy or integration with real delivery platforms.
