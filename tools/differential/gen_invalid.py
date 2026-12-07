import json
import os
tools=[e["tool"] for e in json.load(open(os.path.join(os.path.dirname(os.path.abspath(__file__)),"../../assets/catalog.json")))]
cases=[]
for t in tools:
    s=t["inputSchema"]; props=s.get("properties",{}); calls=[[t["name"],{}],[t["name"],{"zz_unknown":1}]]
    for k,p in props.items():
        ty=p.get("type")
        wrong={"string":5,"integer":"x","number":"x","boolean":"x","array":"x","object":"x"}.get(ty if isinstance(ty,str) else "", None)
        if wrong is not None: calls.append([t["name"],{k:wrong}])
        if ty=="integer" or ty=="number":
            if "minimum" in p: calls.append([t["name"],{k:p["minimum"]-1}])
            if "exclusiveMinimum" in p: calls.append([t["name"],{k:p["exclusiveMinimum"]}])
            if "maximum" in p: calls.append([t["name"],{k:p["maximum"]+1}])
            if ty=="integer": calls.append([t["name"],{k:1.5}])
        if ty=="string":
            if p.get("minLength"): calls.append([t["name"],{k:""}])
            if "enum" in p: calls.append([t["name"],{k:"zz-not-an-option"}])
            if p.get("maxLength") and p["maxLength"]<5000: calls.append([t["name"],{k:"y"*(p["maxLength"]+1)}])
        if ty=="array":
            calls.append([t["name"],{k:[None]}])
            if p.get("minItems"): calls.append([t["name"],{k:[]}])
    cases.append({"name":"invalid_"+t["name"],"calls":calls,"rules":[{"path":"^/(?!about)","status":599,"body":{}}]})
json.dump(cases,open("cases_invalid.json","w"))
print(len(cases), sum(len(c["calls"]) for c in cases))
