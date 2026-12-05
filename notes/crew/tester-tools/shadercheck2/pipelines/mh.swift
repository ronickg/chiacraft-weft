// mh (mac-shaders, 12-05): builds one Metal render pipeline from a vertex and a fragment .metal file
// (shadercheck2's SPIRV-Cross output), as MoltenVK does, so Apple's GPU backend compiles them. `xcrun
// metal` stops at AIR and never reaches that backend: the entity and model fragments it passed
// crashed the M3 Max's MTLCompilerService (SIGBUS in its LLVM backend) in every game on a Mac.
// Never draws. Env: MH_MATH=safe|relaxed (default fast, MoltenVK's), MH_NOOPT=1 (optimise for size).
import Metal
import Foundation

let args = CommandLine.arguments
guard args.count >= 3 else { print("usage: mh <vert.metal> <frag.metal>"); exit(2) }
let dev = MTLCreateSystemDefaultDevice()!
let opts = MTLCompileOptions()
opts.languageVersion = .version3_1
let mm = ProcessInfo.processInfo.environment["MH_MATH"] ?? "fast"
opts.mathMode = mm == "safe" ? .safe : mm == "relaxed" ? .relaxed : .fast
if ProcessInfo.processInfo.environment["MH_NOOPT"] != nil { opts.optimizationLevel = .size }
func lib(_ p: String) -> MTLLibrary {
    let src = try! String(contentsOfFile: p, encoding: .utf8)
    do { return try dev.makeLibrary(source: src, options: opts) } catch { print("FRONTEND FAIL \(p): \(error)"); exit(3) }
}
let vl = lib(args[1]), fl = lib(args[2])
func fnIn(_ l: MTLLibrary, _ kind: String) -> MTLFunction {
    for n in l.functionNames { if let f = l.makeFunction(name: n), (kind == "v" ? f.functionType == .vertex : f.functionType == .fragment) { return f } }
    print("no \(kind) function"); exit(4)
}
let vf = fnIn(vl, "v"), ff = fnIn(fl, "f")
let d = MTLRenderPipelineDescriptor()
d.vertexFunction = vf; d.fragmentFunction = ff
if let attrs = vf.vertexAttributes, !attrs.isEmpty {
    let vd = MTLVertexDescriptor(); var off = 0
    for a in attrs where a.isActive {
        let (fmt, size): (MTLVertexFormat, Int) = {
            switch a.attributeType {
            case .float: return (.float, 4); case .float2: return (.float2, 8); case .float3: return (.float3, 12); case .float4: return (.float4, 16)
            case .uint: return (.uint, 4); case .uint2: return (.uint2, 8); case .uint3: return (.uint3, 12); case .uint4: return (.uint4, 16)
            case .int: return (.int, 4); case .int2: return (.int2, 8); case .int3: return (.int3, 12); case .int4: return (.int4, 16)
            default: return (.float4, 16)
            }
        }()
        vd.attributes[a.attributeIndex].format = fmt; vd.attributes[a.attributeIndex].offset = off; vd.attributes[a.attributeIndex].bufferIndex = 30
        off += size
    }
    vd.layouts[30].stride = max(off, 4)
    d.vertexDescriptor = vd
}
// Colour outputs from the fragment's `[[color(n)]]` members.
let fsrc = try! String(contentsOfFile: args[2], encoding: .utf8)
let re = try! NSRegularExpression(pattern: "^\\s*(\\w+?)(\\d)?\\s+\\w+\\s*\\[\\[color\\((\\d)\\)\\]\\]", options: [.anchorsMatchLines])
for m in re.matches(in: fsrc, range: NSRange(fsrc.startIndex..., in: fsrc)) {
    let t = String(fsrc[Range(m.range(at: 1), in: fsrc)!]); let i = Int(fsrc[Range(m.range(at: 3), in: fsrc)!])!
    d.colorAttachments[i].pixelFormat = t.hasPrefix("uint") ? .rgba32Uint : t.hasPrefix("int") ? .rgba32Sint : .rgba16Float
}
d.depthAttachmentPixelFormat = .depth32Float
let t0 = Date()
do {
    _ = try dev.makeRenderPipelineState(descriptor: d)
    print(String(format: "OK %.2f s %@", Date().timeIntervalSince(t0), args[2]))
} catch {
    print(String(format: "PIPELINE FAIL %.2f s %@: %@", Date().timeIntervalSince(t0), args[2], "\(error)"))
    exit(1)
}
