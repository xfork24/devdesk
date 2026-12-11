// Credential-free release-evidence fixture driven by the real domain Worker.
const candidate = {
  id: "candidate-17",
  status: "ready",
  artifact: "candidate-17:ready",
};
const cached = {
  candidate_ref: candidate.id,
  tested_ref: "candidate-16",
  passed: true,
};

function fail(code, message) {
  throw Object.assign(new Error(message), { code });
}

export const handlers = {
  "software-development.p5a.read-evidence"() {
    return cached;
  },

  "software-development.p5a.refresh-evidence"({ evidence }) {
    if (
      evidence.candidate_ref !== candidate.id ||
      evidence.tested_ref !== cached.tested_ref
    ) {
      fail(
        "unexpected_candidate",
        "Refresh requires the observed stale receipt for the active candidate.",
      );
    }
    // Re-run the fixture's release check on the actual current artifact.
    const [artifactId, state] = candidate.artifact.split(":");
    const passed =
      artifactId === candidate.id &&
      state === candidate.status &&
      state === "ready";
    return { candidate_ref: candidate.id, tested_ref: artifactId, passed };
  },

  "software-development.p5a.verify-evidence"({ evidence }) {
    if (
      evidence.candidate_ref !== candidate.id ||
      evidence.tested_ref !== candidate.id
    ) {
      fail(
        "stale_candidate_receipt",
        `Expected tests for ${candidate.id}; received ${evidence.tested_ref}.`,
      );
    }
    if (evidence.passed !== true)
      fail("candidate_tests_failed", "The candidate did not pass.");
    return { verified: true, candidate_ref: candidate.id };
  },
};
