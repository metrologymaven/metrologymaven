"""Independent QIF fixtures. Uses Python rfc8785 and jsonschema, not the Rust implementations."""
import hashlib
import json
from pathlib import Path
from copy import deepcopy
from xml.sax.saxutils import quoteattr
import rfc8785
import jsonschema

here = Path(__file__).resolve().parent
qif = here.parent
root = qif.parents[2]
schema = json.loads((root/"crates/fid-qif-model/qif-json.schema.json").read_bytes())
jsonschema.Draft202012Validator.check_schema(schema)
validator = jsonschema.Draft202012Validator(schema)
ns = "http://qifstandards.org/xsd/qif3"
qpid = "4fe4bc76-78c7-4bfa-a14f-09e3159df650"


def save(name, data):
    path = here/name
    path.parent.mkdir(exist_ok=True, parents=True)
    path.write_bytes(data if isinstance(data,bytes) else data.encode())


def document(attrs=(), num=1):
    xml = f'<QIFDocument xmlns="{ns}" versionQIF="3.0.0" idMax="{num}"><QPId>{qpid}</QPId>'
    q = {"@versionQIF":"3.0.0","@idMax":num,"QPId":qpid}
    if attrs:
        xml += f'<Attributes n="{len(attrs)}">'
        items = []
        for i,(kind,value) in enumerate(attrs):
            tag = f"Attribute{kind}"
            xml += f'<{tag} name="V{i}" value={quoteattr(value)}/>'
            items.append({tag:{"$type":tag+"Type","@name":f"V{i}","@value":value}})
        xml += "</Attributes>"
        q["Attributes"] = {"@n":len(attrs),"$el":items}
    if len(attrs)==5:
        q["FileUnits"] = {"PrimaryUnits":{"LinearUnit":{"UnitName":"mm"}}}
        xml += "<FileUnits><PrimaryUnits><LinearUnit><UnitName>mm</UnitName></LinearUnit></PrimaryUnits></FileUnits>"
    doc = {"$form":"qif-json/lossless@1","QIFDocument":q}
    validator.validate(doc)
    return xml+"</QIFDocument>",doc


vectors = []
for i in range(24):
    x,doc = document([("D1", f"{i}.50"),("Str",f"Ø {i} ± 𝄞"),("I1",str(2**53+i))],i+1)
    data = rfc8785.dumps(doc)
    vectors.append({"doc":doc,"canonical":data.decode(),"digest":"sha256:"+hashlib.sha256(data).hexdigest()})
save("digest/vectors.json", rfc8785.dumps(vectors))
for name,attrs in [("minimal",[]),("choice_order",[("Str","A"),("D1","1.50"),("Str","A")]),
                   ("lexical",[("D1",x) for x in ["1.50","1.0E3","INF","-0"]]+[("I1","4294967297")])]:
    x,doc = document(attrs)
    save(f"proj/{name}.qif",x)
    save(f"proj/golden/{name}.json",rfc8785.dumps(doc))
save("digest/doc.qif",x)
save("cmd/ok.json",rfc8785.dumps(doc))
bad = deepcopy(doc)
bad["QIFDocument"]["Attributes"]["$el"][0]["AttributeD1"]["@value"] = 1.5
save("cmd/bad_schema.json",rfc8785.dumps(bad))
for sub in ["cmd","agent"]:
    save(f"{sub}/summary.json",rfc8785.dumps({"$form":"summary@1"}))
x,d = document([("Str",str(i)) for i in range(17)])
save("agent/model.qif",x)
d["$form"]="qif-json/agent@1"


def derived(x):
    if isinstance(x,dict):
        for v in x.values():
            derived(v)
        x["$derived"]={"display_name":"untrusted"}
    elif isinstance(x,list):
        for v in x:
            derived(v)


derived(d)
d["$derived"]["display_name"]="edited"
save("agent/agent_edited.json",rfc8785.dumps(d))
save("../xml/valid/missing_child.qif",document()[0].replace(f"<QPId>{qpid}</QPId>",""))
save("../xml/valid/count_off.qif",document([("Str","v")]*4)[0].replace('n="4"', 'n="3"'))
save("../xml/valid/many_errors.qif",document([("Str","v")]*250)[0].replace('<AttributeStr ', '<AttributeStr bad="x" '))
save("../xml/valid/dangling_keyref.qif",'<Items xmlns="urn:mini"><Item id="4"/><Ref target="6"/></Items>')
save("../xml/valid/xsitype.qif",'<Items xmlns="urn:mini" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"><Item xsi:type="SpecialType" id="1" note="x"/><Ref target="1"/></Items>')
