"""Expand constant ONNX weights once for local CPU inference. Requires numpy and onnx."""
import argparse
import hashlib
from pathlib import Path

import numpy as np
import onnx
from onnx import numpy_helper

WEIGHTS = {
    "dit_120ms": "1d2bb292220ac718efba40cf4fdf8175d330efd6273970774038b46a35682dea",
    "vocoder": "8f1153cee321abc3e684744390f0f1c41848c9fa0038af34fc9be2ef0f4fc0f2",
}


def expand(source, destination):
    graph_model = onnx.load(source)
    graph = graph_model.graph
    weights = {w.name: w for w in graph.initializer}
    for node in list(graph.node):
        if node.op_type != "DequantizeLinear" or not all(k in weights for k in node.input):
            continue
        x, scale, zero = [numpy_helper.to_array(weights[k]) for k in node.input]
        axis = next((a.i for a in node.attribute if a.name == "axis"), 1)
        shape = [1] * x.ndim
        if scale.size > 1:
            shape[axis] = scale.size
        data = (x.astype(np.float32) - zero.reshape(shape)) * scale.reshape(shape)
        graph.initializer.append(numpy_helper.from_array(data, node.output[0]))
        graph.node.remove(node)
    used = {k for node in graph.node for k in node.input}
    for w in list(graph.initializer):
        if w.name not in used:
            graph.initializer.remove(w)
    onnx.checker.check_model(graph_model)
    temp = destination.with_suffix(".tmp")
    onnx.save(graph_model, temp)
    temp.replace(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    folder = parser.parse_args().folder
    for name, digest in WEIGHTS.items():
        path = folder / f"{name}.onnx"
        if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
            raise ValueError(f"Unexpected model version in {path}")
        expand(path, folder / f"{name}.static.onnx")
