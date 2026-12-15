declare global {
  interface SymbolConstructor {
    readonly dispose: unique symbol;
  }
}

export type Version = "2.0" | "3.0" | "3.1";
export type AnalyzeMode = "strict" | "relaxed";
export type ErrorPhase =
  | "invalid_input"
  | "parse"
  | "semantic"
  | "lower"
  | "verify"
  | "stats"
  | "inline"
  | "lift"
  | "emit"
  | "compile"
  | "simulate"
  | "budget";
export type Severity = "error" | "warning" | "note";
export type LabelStyle = "primary" | "secondary";
export type IrProfile = "pure_unitary" | "static" | "dynamic_feedback" | "full_hybrid";
export type Precision = "double" | "single";
export type OutputKind = "statevector" | "samples" | "stabilizer_samples";
export type SampleAlgorithmRequest = "auto" | "statevector" | "stabilizer";
export type Pauli = "I" | "X" | "Y" | "Z";
export type UGateConvention = "qiskit" | "spec_su2";
export type LiftInput = "require_reset" | "host_prepared" | "reset_to_zero";

export type SafeU64 = number | bigint | string;

export interface Utf16Position {
  line: number;
  character: number;
}

export interface DiagnosticSpan {
  sourceId: string;
  filename: string;
  startByte: number;
  endByte: number;
  startUtf16: Utf16Position;
  endUtf16: Utf16Position;
}

export interface DiagnosticLabel {
  style: LabelStyle;
  message?: string;
  span?: DiagnosticSpan;
}

export interface Diagnostic {
  severity: Severity;
  code?: string;
  message: string;
  labels: DiagnosticLabel[];
  notes: string[];
}

export interface QasmError {
  phase: ErrorPhase;
  message: string;
  diagnostics: Diagnostic[];
  diagnosticsTruncated: boolean;
  rendered: string;
}

export interface InputLimits {
  maxBytes?: SafeU64;
  maxTotalIncludeBytes?: SafeU64;
  maxIncludes?: number;
  maxDiagnostics?: number;
}

export interface AnalyzeOptions {
  version?: Version | "auto";
  filename?: string;
  sourceId?: string;
  mode?: AnalyzeMode;
  includes?: Record<string, string>;
  limits?: InputLimits;
}

export interface LowerOptions {
  maxOps?: SafeU64;
  maxWork?: SafeU64;
  allowUninitialized?: boolean;
}

export interface EmitOptions {
  inlineIncludes?: boolean;
  preserveStdlibInclude?: boolean;
  maxBytes?: SafeU64;
}

export interface StatsOptions {
  maxWork?: SafeU64;
}

export type InlineBasis = "all_standard" | "universal_u_cx" | { custom: string[] };

export interface InlineOptions {
  basis?: InlineBasis;
  allowOpaque?: boolean;
  maxInlinedOps?: SafeU64;
  maxCallDepth?: SafeU64;
  maxPowUnroll?: number;
  maxGeneratedExprs?: SafeU64;
  maxWork?: SafeU64;
  pruneUnusedGates?: boolean;
}

export interface ToQasm2Options {
  uConvention?: UGateConvention;
  dropUncontrolledGphase?: boolean;
  synthesizeStandardGateDefs?: boolean;
  maxStatements?: SafeU64;
  maxWork?: SafeU64;
  maxBarrierQubits?: SafeU64;
  maxBytes?: SafeU64;
}

export interface ToQasm3Options {
  version?: "3.0" | "3.1";
  input?: LiftInput;
  maxBytes?: SafeU64;
  maxWork?: SafeU64;
}

export interface ConvertOptions {
  analyze?: AnalyzeOptions;
  lower?: LowerOptions;
  toQasm2?: ToQasm2Options;
  toQasm3?: ToQasm3Options;
}

export type GateModifier =
  | { kind: "inv" }
  | { kind: "pow"; exponent: number }
  | { kind: "ctrl"; qubits: number[] }
  | { kind: "negCtrl"; qubits: number[] };

export interface VerifyOptions {
  maxOps?: SafeU64;
  maxWork?: SafeU64;
  maxOperands?: SafeU64;
  maxExprNodes?: SafeU64;
  maxExprDepth?: SafeU64;
}

export interface QregInfo {
  name: string;
  offset: number;
  length: number;
}

export interface GateCount {
  name: string;
  count: number;
}

export type DepthEstimate = { kind: "exact"; value: number } | { kind: "dynamic" };

export interface CircuitStats {
  numQubits: number;
  numQregs: number;
  numClbits: number;
  numVars: number;
  numGateDefs: number;
  numOpaqueDefs: number;
  numBlocks: number;
  totalOps: number;
  standardGateCounts: GateCount[];
  userGateCounts: GateCount[];
  singleQubitGates: number;
  twoQubitGates: number;
  multiQubitGates: number;
  measureCount: number;
  resetCount: number;
  barrierCount: number;
  controlFlowOps: number;
  depth: DepthEstimate;
  profile: IrProfile;
  requirements: string[];
}

export interface PauliOp {
  qubit: number;
  op: Pauli;
}

export interface PauliTerm {
  coeff: number;
  ops: PauliOp[];
}

export interface SimCompileOptions {
  precision?: Precision;
  fusion?: boolean;
  cachePrefix?: boolean;
  stabilizerJoint?: boolean;
  compressQubits?: boolean;
  splitComponents?: boolean;
  maxInstructions?: SafeU64;
  maxWork?: SafeU64;
}

export interface SimResourceLimits {
  maxThreads?: number;
  maxBytes?: SafeU64;
  maxShots?: SafeU64;
  maxOutputBytes?: SafeU64;
  maxExecutionWork?: SafeU64;
}

export interface RunOptions {
  shots?: SafeU64;
  seed?: SafeU64;
  memory?: boolean;
}

export interface ClassicalRegisterLayout {
  name: string;
  offset: number;
  width: number;
}

export interface SampleMetadata {
  precision: Precision;
  threads: number;
  shots: number;
  seed: string;
  rng: string;
  algorithm: string;
  numQubits: number;
  executionWidth: number;
  evolutions: number;
}

export interface SampleResult {
  layout: ClassicalRegisterLayout[];
  counts: [string, number][];
  memory?: string[];
  metadata: SampleMetadata;
}

export interface ResourceEstimate {
  precision: Precision;
  threads: number;
  workerBytes: number;
  prefixBytes: number;
  planBytes: number;
  stateBytes: number;
  shots: number;
  algorithm?: string;
  classicalBytes: number;
  measurementBytes: number;
  indexBytes: number;
  layoutBytes: number;
  countsBytes: number;
  memoryBytes: number;
  outputBytes: number;
  peakBytes: number;
  executionWork: number;
  withinLimits: boolean;
}

export interface WorkerAnalysisSummary {
  ok: boolean;
  version?: Version;
  diagnostics: Diagnostic[];
  diagnosticsTruncated: boolean;
  rendered: string;
}

export function init(
  input?: WebAssembly.Module | ArrayBuffer | Uint8Array | URL | Response | string,
): Promise<void>;

export function detectVersion(source: string): Version | undefined;
export function analyze(source: string, options?: AnalyzeOptions): AnalysisResult;
export function normalize(
  source: string,
  analyzeOptions?: AnalyzeOptions,
  emitOptions?: EmitOptions,
): string;
export function qasm2ToQasm3(source: string, options?: ConvertOptions): string;
export function qasm3ToQasm2(source: string, options?: ConvertOptions): string;

export class AnalysisResult {
  readonly ok: boolean;
  readonly version: Version | undefined;
  readonly diagnostics: Diagnostic[];
  readonly diagnosticsTruncated: boolean;
  renderDiagnostics(rich?: boolean): string;
  takeProgram(): Program | undefined;
  free(): void;
  [Symbol.dispose](): void;
}

export class Program {
  readonly version: Version;
  toIr(options?: LowerOptions): Circuit;
  emit(options?: EmitOptions): string;
  free(): void;
  [Symbol.dispose](): void;
}

export class Circuit {
  readonly numQubits: number;
  readonly numClbits: bigint;
  readonly profile: IrProfile;
  readonly requirements: string[];
  readonly qregs: QregInfo[];
  physicalQubit(logical: number): number | undefined;
  stats(options?: StatsOptions): CircuitStats;
  inlineGates(options?: InlineOptions): Circuit;
  toQasm2(options?: ToQasm2Options): string;
  toQasm3(options?: ToQasm3Options): string;
  free(): void;
  [Symbol.dispose](): void;
}

export class CircuitBuilder {
  constructor();
  addQreg(name: string, length: number): number;
  qubit(regId: number, index: number): number;
  addBit(name: string): number;
  addBitReg(name: string, length: number): number;
  gate(
    gateName: string,
    params: Float64Array | number[],
    qubits: Uint32Array | number[],
    modifiers?: GateModifier[],
  ): void;
  measure(qubit: number, varId?: number, bitIndex?: number): void;
  reset(qubit: number): void;
  barrier(qubits?: Uint32Array | number[]): void;
  build(options?: VerifyOptions): Circuit;
  free(): void;
  [Symbol.dispose](): void;
}

export class ExecutionPlan {
  readonly outputKind: OutputKind;
  readonly numQubits: number;
  readonly numClbits: bigint;
  readonly executionWidth: number;
  readonly precision: Precision;
  free(): void;
  [Symbol.dispose](): void;
}

export class ParameterizedPlan {
  readonly numParameters: number;
  readonly outputKind: OutputKind;
  readonly numQubits: number;
  readonly numClbits: bigint;
  readonly precision: Precision;
  bind(values: Float64Array | number[]): void;
  free(): void;
  [Symbol.dispose](): void;
}

export class Simulator {
  constructor(compile?: SimCompileOptions, limits?: SimResourceLimits);
  compile(circuit: Circuit, outputKind: OutputKind): ExecutionPlan;
  estimateResources(plan: ExecutionPlan): ResourceEstimate;
  estimateRunResources(plan: ExecutionPlan, options?: RunOptions): ResourceEstimate;
  run(plan: ExecutionPlan, options?: RunOptions): SampleResult;
  sample(
    circuit: Circuit,
    options?: RunOptions,
    algorithm?: SampleAlgorithmRequest,
  ): SampleResult;
  expectation(plan: ExecutionPlan, terms: PauliTerm[]): number;
  expectationBatch(plans: ExecutionPlan[], terms: PauliTerm[]): Float64Array;
  compileParameterized(circuit: Circuit, outputKind: OutputKind): ParameterizedPlan;
  runParameterized(plan: ParameterizedPlan, options?: RunOptions): SampleResult;
  expectationParameterized(plan: ParameterizedPlan, terms: PauliTerm[]): number;
  sweepExpectation(
    plan: ParameterizedPlan,
    flatParams: Float64Array | number[],
    terms: PauliTerm[],
  ): Float64Array;
  free(): void;
  [Symbol.dispose](): void;
}

export class Statevector {
  static zero(numQubits: number, limits?: SimResourceLimits): Statevector;
  readonly numQubits: number;
  apply(gateName: string, params: Float64Array | number[], qubits: Uint32Array | number[]): void;
  measure(qubit: number, threshold: number): boolean;
  reset(qubit: number, threshold: number): void;
  sample(qubits: Uint32Array | number[], options?: RunOptions): SampleResult;
  probability(basisIndex: SafeU64): number;
  probabilities(): Float64Array;
  amplitudes(): Float64Array;
  writeAmplitudesInto(dst: Float64Array): number;
  writeProbabilitiesInto(dst: Float64Array): number;
  expectation(terms: PauliTerm[]): number;
  free(): void;
  [Symbol.dispose](): void;
}

export class Statevector32 {
  static zero(numQubits: number, limits?: SimResourceLimits): Statevector32;
  readonly numQubits: number;
  apply(gateName: string, params: Float64Array | number[], qubits: Uint32Array | number[]): void;
  measure(qubit: number, threshold: number): boolean;
  reset(qubit: number, threshold: number): void;
  sample(qubits: Uint32Array | number[], options?: RunOptions): SampleResult;
  probability(basisIndex: SafeU64): number;
  probabilities(): Float64Array;
  amplitudes(): Float32Array;
  writeAmplitudesInto(dst: Float32Array): number;
  writeProbabilitiesInto(dst: Float64Array): number;
  expectation(terms: PauliTerm[]): number;
  free(): void;
  [Symbol.dispose](): void;
}

export class QasmKitWorker {
  static create(options?: { workerUrl?: string | URL }): Promise<QasmKitWorker>;
  detectVersion(source: string): Promise<Version | undefined>;
  normalize(
    source: string,
    analyzeOptions?: AnalyzeOptions,
    emitOptions?: EmitOptions,
  ): Promise<string>;
  qasm2ToQasm3(source: string, options?: ConvertOptions): Promise<string>;
  qasm3ToQasm2(source: string, options?: ConvertOptions): Promise<string>;
  analyze(
    source: string,
    options?: AnalyzeOptions,
    rich?: boolean,
  ): Promise<WorkerAnalysisSummary>;
  sample(
    source: string,
    runOptions?: RunOptions,
    options?: {
      analyzeOptions?: AnalyzeOptions;
      lowerOptions?: LowerOptions;
      compileOptions?: SimCompileOptions;
      limits?: SimResourceLimits;
      algorithm?: SampleAlgorithmRequest;
    },
  ): Promise<SampleResult>;
  expectation(
    source: string,
    terms: PauliTerm[],
    options?: {
      analyzeOptions?: AnalyzeOptions;
      lowerOptions?: LowerOptions;
      compileOptions?: SimCompileOptions;
      limits?: SimResourceLimits;
    },
  ): Promise<number>;
  sweepExpectation(
    source: string,
    flatParams: Float64Array | number[],
    terms: PauliTerm[],
    options?: {
      analyzeOptions?: AnalyzeOptions;
      lowerOptions?: LowerOptions;
      compileOptions?: SimCompileOptions;
      limits?: SimResourceLimits;
    },
  ): Promise<Float64Array>;
  terminate(): Promise<void>;
}
