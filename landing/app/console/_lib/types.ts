export type ApiState = "loading" | "live" | "demo" | "error" | "empty";

export type PlcPhase =
  | "Pending"
  | "Connecting"
  | "Connected"
  | "DriftDetected"
  | "Correcting"
  | "Failed";

export type Strategy = "Auto" | "Alert" | "Halt";
export type Criticality = "SafetyCritical" | "High" | "Medium" | "Low";

export interface IndustrialPLC {
  metadata: {
    name: string;
    namespace?: string;
    uid?: string;
    creationTimestamp?: string;
  };
  spec: {
    deviceAddress: string;
    port: number;
    protocol?: string;
    registers: RegisterSpec[];
    tags?: string[];
  };
  status?: {
    phase?: PlcPhase | string;
    lastUpdate?: string;
    lastError?: string;
    message?: string;
    registers?: RegisterStatus[];
  };
}

export interface RegisterSpec {
  name: string;
  address: number;
  desiredValue: number;
  remediation: {
    strategy: Strategy;
    pollIntervalSecs: number;
    maxCorrectionsPerHour: number;
    cooldownSecs: number;
  };
  criticality?: Criticality | string;
  unit?: string;
  minValue?: number;
  maxValue?: number;
  deadband?: number;
}

export interface RegisterStatus {
  name: string;
  address: number;
  currentValue?: number;
  inSync: boolean;
  driftEvents: number;
  correctionsApplied: number;
  strategy: Strategy;
  lastDriftAt?: string;
  lastCorrectionAt?: string;
  recentCorrections?: Array<{ timestamp: string; value: number }>;
}

export interface RegisterView {
  name: string;
  address: number;
  desiredValue: number;
  currentValue: number | undefined;
  inSync: boolean;
  strategy: Strategy;
  criticality: string;
  driftEvents: number;
  correctionsApplied: number;
}

export interface PlcView {
  name: string;
  namespace: string;
  address: string;
  port: number;
  phase: string;
  driftCount: number;
  corrections: number;
  registers: RegisterView[];
}

export interface SimulationRequest {
  strategy: Strategy;
  desiredValue: number;
  currentValue: number;
  cooldownSecs: number;
  maxCorrectionsPerHour: number;
  correctionsLastHour: number;
  lastCorrectionElapsedSecs: number;
}

export interface SimulationResponse {
  verdict: string;
  action: string;
  reason: string;
  risk: string;
}

export interface ApiError {
  error: string;
  detail: string;
}

export interface HealthResponse {
  status: "ok";
  service: "setpoint-api";
  version: string;
  timestamp: string;
  kubeClientLoaded: boolean;
  mode: "demo-ready" | "demo-fallback";
}

export interface AuditResponse {
  verifyingKey: string;
  blocks: Array<{
    index: number;
    timestamp: string;
    data: string;
    previousHash: string;
    hash: string;
    signature: string;
    publicKey: string;
  }>;
  isMock: boolean;
}

export interface EventRecord {
  timestamp: string;
  name: string;
  reason: string;
  message: string;
  type: string;
}

export type LogLevel = "INFO" | "WARN" | "OK" | "FAIL";

export interface LogEntry {
  id: string;
  time: string;
  level: LogLevel;
  message: string;
}
