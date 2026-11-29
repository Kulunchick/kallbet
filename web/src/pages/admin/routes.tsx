import type { RouteObject } from "react-router";

import { MonitoringPage } from "./MonitoringPage";

const routes: RouteObject[] = [{ path: "/admin/monitoring", element: <MonitoringPage /> }];

export default routes;
