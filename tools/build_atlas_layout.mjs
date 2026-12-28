// Pure numerical worker for the offline builder. The compact view contains
// every admitted module and relation, without the full declaration receipts.
import { readFileSync } from "node:fs";
import { validateView } from "../site/assets/atlas-startup-view.mjs";
import { createPublicModel, computeLayout } from "../site/assets/atlas-public-core.mjs";
import { mathematicalArchitecture } from "../site/assets/architecture-core.mjs";
import { theoryModel, theoryLayout, documentPositions } from "../site/assets/atlas-theory-core.mjs";
import { buildFlowPreview } from "./build_atlas_flow_preview.mjs";

const { view, manifest } = JSON.parse(readFileSync(0, "utf8"));
const model = createPublicModel(validateView(view, manifest));
if (process.argv[2] === "positions") {
  process.stdout.write(JSON.stringify(computeLayout(model)));
} else if (process.argv[2] === "directed") {
  const architecture = mathematicalArchitecture(model);
  const theory = theoryModel(model, architecture);
  process.stdout.write(JSON.stringify({
    dependency_positions: documentPositions(model, theoryLayout(theory, architecture)),
    flowPreview: buildFlowPreview(theory, architecture, manifest.atlas_graph_digest),
  }));
} else {
  throw new Error("Unknown Atlas simulation.");
}
