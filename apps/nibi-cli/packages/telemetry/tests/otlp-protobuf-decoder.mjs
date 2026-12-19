// OTLP v1 protobuf 请求解码器（仅供本地测试与 TTFT 诊断接收器使用）。
// @opentelemetry/otlp-transformer >= 0.218.0 移除了 internal generated/root.js 与 protobufjs 依赖，
// 这里按 OTLP collector/trace/metrics v1 冻结的 proto3 wire tag 直接解码，避免绑定第三方内部文件结构。

const textDecoder = new TextDecoder();

class ProtobufReader {
  constructor(bytes, start = 0, end = bytes.length) {
    this.bytes = bytes;
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.pos = start;
    this.end = end;
  }

  readVarint() {
    let result = 0n;
    let shift = 0n;
    while (this.pos < this.end) {
      const byte = this.bytes[this.pos++];
      result |= BigInt(byte & 0x7f) << shift;
      if ((byte & 0x80) === 0) {
        return result;
      }
      shift += 7n;
    }
    throw new RangeError("Unexpected EOF while reading protobuf varint");
  }

  readSubRange() {
    const length = Number(this.readVarint());
    const start = this.pos;
    const end = start + length;
    if (length < 0 || end > this.end) {
      throw new RangeError("Invalid protobuf length-delimited field bounds");
    }
    this.pos = end;
    return [start, end];
  }

  readBytesBase64() {
    const [start, end] = this.readSubRange();
    return Buffer.from(this.bytes.subarray(start, end)).toString("base64");
  }

  readString() {
    const [start, end] = this.readSubRange();
    return textDecoder.decode(this.bytes.subarray(start, end));
  }

  readDouble() {
    const value = this.view.getFloat64(this.pos, true);
    this.pos += 8;
    return value;
  }

  readFixed64String() {
    const value = BigInt.asUintN(64, this.view.getBigUint64(this.pos, true));
    this.pos += 8;
    return value.toString();
  }

  readSfixed64String() {
    const value = this.view.getBigInt64(this.pos, true);
    this.pos += 8;
    return value.toString();
  }

  skipField(wireType) {
    if (wireType === 0) {
      this.readVarint();
      return;
    }
    if (wireType === 1) {
      this.pos += 8;
      return;
    }
    if (wireType === 2) {
      this.readSubRange();
      return;
    }
    if (wireType === 5) {
      this.pos += 4;
      return;
    }
    throw new Error(`Unsupported protobuf wire type: ${wireType}`);
  }
}

function decodeMessage(bytes, start, end, initial, onField) {
  const reader = new ProtobufReader(bytes, start, end);
  while (reader.pos < reader.end) {
    const tag = Number(reader.readVarint());
    const fieldNumber = tag >>> 3;
    const wireType = tag & 0x7;
    if (!onField(initial, fieldNumber, wireType, reader)) {
      reader.skipField(wireType);
    }
  }
  return initial;
}

function decodeKeyValue(bytes, start, end) {
  return decodeMessage(
    bytes,
    start,
    end,
    { key: "", value: undefined },
    (target, field, wire, r) => {
      if (field === 1 && wire === 2) {
        target.key = r.readString();
        return true;
      }
      if (field === 2 && wire === 2) {
        const [s, e] = r.readSubRange();
        target.value = decodeAnyValue(bytes, s, e);
        return true;
      }
      return false;
    },
  );
}

function decodeAnyValue(bytes, start, end) {
  return decodeMessage(bytes, start, end, {}, (target, field, wire, r) => {
    if (field === 1 && wire === 2) {
      target.stringValue = r.readString();
      return true;
    }
    if (field === 2 && wire === 0) {
      target.boolValue = r.readVarint() !== 0n;
      return true;
    }
    if (field === 3 && wire === 0) {
      target.intValue = BigInt.asIntN(64, r.readVarint()).toString();
      return true;
    }
    if (field === 4 && wire === 1) {
      target.doubleValue = r.readDouble();
      return true;
    }
    if (field === 5 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.arrayValue = decodeMessage(bytes, s, e, { values: [] }, (arr, f, w, ar) => {
        if (f === 1 && w === 2) {
          const [is, ie] = ar.readSubRange();
          arr.values.push(decodeAnyValue(bytes, is, ie));
          return true;
        }
        return false;
      });
      return true;
    }
    if (field === 6 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.kvlistValue = decodeMessage(bytes, s, e, { values: [] }, (list, f, w, lr) => {
        if (f === 1 && w === 2) {
          const [is, ie] = lr.readSubRange();
          list.values.push(decodeKeyValue(bytes, is, ie));
          return true;
        }
        return false;
      });
      return true;
    }
    if (field === 7 && wire === 2) {
      target.bytesValue = r.readBytesBase64();
      return true;
    }
    return false;
  });
}

function decodeResource(bytes, start, end) {
  return decodeMessage(
    bytes,
    start,
    end,
    { attributes: [], droppedAttributesCount: 0 },
    (target, field, wire, r) => {
      if (field === 1 && wire === 2) {
        const [s, e] = r.readSubRange();
        target.attributes.push(decodeKeyValue(bytes, s, e));
        return true;
      }
      if (field === 2 && wire === 0) {
        target.droppedAttributesCount = Number(r.readVarint());
        return true;
      }
      return false;
    },
  );
}

function decodeScope(bytes, start, end) {
  return decodeMessage(
    bytes,
    start,
    end,
    { name: "", version: "", attributes: [] },
    (target, field, wire, r) => {
      if (field === 1 && wire === 2) {
        target.name = r.readString();
        return true;
      }
      if (field === 2 && wire === 2) {
        target.version = r.readString();
        return true;
      }
      if (field === 3 && wire === 2) {
        const [s, e] = r.readSubRange();
        target.attributes.push(decodeKeyValue(bytes, s, e));
        return true;
      }
      return false;
    },
  );
}

function decodeSpan(bytes, start, end) {
  return decodeMessage(
    bytes,
    start,
    end,
    { traceId: "", spanId: "", name: "", attributes: [], events: [] },
    (target, field, wire, r) => {
      if (field === 1 && wire === 2) {
        target.traceId = r.readBytesBase64();
        return true;
      }
      if (field === 2 && wire === 2) {
        target.spanId = r.readBytesBase64();
        return true;
      }
      if (field === 5 && wire === 2) {
        target.name = r.readString();
        return true;
      }
      if (field === 6 && wire === 0) {
        target.kind = Number(r.readVarint());
        return true;
      }
      if (field === 7 && wire === 1) {
        target.startTimeUnixNano = r.readFixed64String();
        return true;
      }
      if (field === 8 && wire === 1) {
        target.endTimeUnixNano = r.readFixed64String();
        return true;
      }
      if (field === 9 && wire === 2) {
        const [s, e] = r.readSubRange();
        target.attributes.push(decodeKeyValue(bytes, s, e));
        return true;
      }
      if (field === 15 && wire === 2) {
        const [s, e] = r.readSubRange();
        target.status = decodeMessage(bytes, s, e, { message: "", code: 0 }, (st, f, w, sr) => {
          if (f === 2 && w === 2) {
            st.message = sr.readString();
            return true;
          }
          if (f === 3 && w === 0) {
            st.code = Number(sr.readVarint());
            return true;
          }
          return false;
        });
        return true;
      }
      return false;
    },
  );
}

function decodeNumberDataPoint(bytes, start, end) {
  return decodeMessage(bytes, start, end, { attributes: [] }, (target, field, wire, r) => {
    if (field === 2 && wire === 1) {
      target.startTimeUnixNano = r.readFixed64String();
      return true;
    }
    if (field === 3 && wire === 1) {
      target.timeUnixNano = r.readFixed64String();
      return true;
    }
    if (field === 4 && wire === 1) {
      target.asDouble = r.readDouble();
      return true;
    }
    if (field === 6 && wire === 1) {
      target.asInt = r.readSfixed64String();
      return true;
    }
    if (field === 7 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.attributes.push(decodeKeyValue(bytes, s, e));
      return true;
    }
    return false;
  });
}

function decodeHistogramDataPoint(bytes, start, end) {
  return decodeMessage(bytes, start, end, { attributes: [] }, (target, field, wire, r) => {
    if (field === 2 && wire === 1) {
      target.startTimeUnixNano = r.readFixed64String();
      return true;
    }
    if (field === 3 && wire === 1) {
      target.timeUnixNano = r.readFixed64String();
      return true;
    }
    if (field === 4 && wire === 1) {
      target.count = r.readFixed64String();
      return true;
    }
    if (field === 5 && wire === 1) {
      target.sum = r.readDouble();
      return true;
    }
    if (field === 9 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.attributes.push(decodeKeyValue(bytes, s, e));
      return true;
    }
    return false;
  });
}

function decodeMetric(bytes, start, end) {
  const decodeDataPoints = (ms, me, decodePoint) =>
    decodeMessage(bytes, ms, me, { dataPoints: [] }, (container, f, w, r) => {
      if (f === 1 && w === 2) {
        const [ps, pe] = r.readSubRange();
        container.dataPoints.push(decodePoint(bytes, ps, pe));
        return true;
      }
      return false;
    });

  return decodeMessage(bytes, start, end, { name: "" }, (target, field, wire, r) => {
    if (field === 1 && wire === 2) {
      target.name = r.readString();
      return true;
    }
    if (field === 2 && wire === 2) {
      target.description = r.readString();
      return true;
    }
    if (field === 3 && wire === 2) {
      target.unit = r.readString();
      return true;
    }
    if (field === 5 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.gauge = decodeDataPoints(s, e, decodeNumberDataPoint);
      return true;
    }
    if (field === 7 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.sum = decodeDataPoints(s, e, decodeNumberDataPoint);
      return true;
    }
    if (field === 9 && wire === 2) {
      const [s, e] = r.readSubRange();
      target.histogram = decodeDataPoints(s, e, decodeHistogramDataPoint);
      return true;
    }
    return false;
  });
}

export function decodeExportTraceServiceRequest(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  return decodeMessage(bytes, 0, bytes.length, { resourceSpans: [] }, (req, field, wire, r) => {
    if (field === 1 && wire === 2) {
      const [rs, re] = r.readSubRange();
      req.resourceSpans.push(
        decodeMessage(bytes, rs, re, { scopeSpans: [] }, (resSpans, rf, rw, rr) => {
          if (rf === 1 && rw === 2) {
            const [s, e] = rr.readSubRange();
            resSpans.resource = decodeResource(bytes, s, e);
            return true;
          }
          if (rf === 2 && rw === 2) {
            const [s, e] = rr.readSubRange();
            resSpans.scopeSpans.push(
              decodeMessage(bytes, s, e, { spans: [] }, (scopeSpans, sf, sw, sr) => {
                if (sf === 1 && sw === 2) {
                  const [ss, se] = sr.readSubRange();
                  scopeSpans.scope = decodeScope(bytes, ss, se);
                  return true;
                }
                if (sf === 2 && sw === 2) {
                  const [ss, se] = sr.readSubRange();
                  scopeSpans.spans.push(decodeSpan(bytes, ss, se));
                  return true;
                }
                return false;
              }),
            );
            return true;
          }
          return false;
        }),
      );
      return true;
    }
    return false;
  });
}

export function decodeExportMetricsServiceRequest(buffer) {
  const bytes = buffer instanceof Uint8Array ? buffer : new Uint8Array(buffer);
  return decodeMessage(bytes, 0, bytes.length, { resourceMetrics: [] }, (req, field, wire, r) => {
    if (field === 1 && wire === 2) {
      const [rs, re] = r.readSubRange();
      req.resourceMetrics.push(
        decodeMessage(bytes, rs, re, { scopeMetrics: [] }, (resMetrics, rf, rw, rr) => {
          if (rf === 1 && rw === 2) {
            const [s, e] = rr.readSubRange();
            resMetrics.resource = decodeResource(bytes, s, e);
            return true;
          }
          if (rf === 2 && rw === 2) {
            const [s, e] = rr.readSubRange();
            resMetrics.scopeMetrics.push(
              decodeMessage(bytes, s, e, { metrics: [] }, (scopeMetrics, sf, sw, sr) => {
                if (sf === 1 && sw === 2) {
                  const [ss, se] = sr.readSubRange();
                  scopeMetrics.scope = decodeScope(bytes, ss, se);
                  return true;
                }
                if (sf === 2 && sw === 2) {
                  const [ss, se] = sr.readSubRange();
                  scopeMetrics.metrics.push(decodeMetric(bytes, ss, se));
                  return true;
                }
                return false;
              }),
            );
            return true;
          }
          return false;
        }),
      );
      return true;
    }
    return false;
  });
}
