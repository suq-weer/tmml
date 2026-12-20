export interface CrashEvidence {
  source: string;
  label: string;
  excerpt: string;
}

export interface CrashCause {
  id: string;
  title: string;
  explanation: string;
  confidence: number;
  suggestion: string;
  evidence: CrashEvidence[];
}

export interface CrashReport {
  name: string;
  kind: 'minecraftCrash' | 'jvmHsErr';
  modifiedAt: number;
  sizeBytes: number;
  sanitized: true;
  sections: { title: string; lines: string[] }[];
}

export interface CrashDiagnosis {
  state: 'idle' | 'collecting' | 'ready' | 'empty' | 'failed';
  title: string;
  summary: string;
  exitReason: string;
  exitCode: number | null;
  signal: string | null;
  causes: CrashCause[];
  hints: string[];
  reports: CrashReport[];
  collectedAt: number | null;
  message: string | null;
}
