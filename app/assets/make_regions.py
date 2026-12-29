"""Which city a game server stands in: assets/look/regions.txt, from the address lists Amazon and Google publish.
    python make_regions.py aws.json gcp.json
(https://ip-ranges.amazonaws.com/ip-ranges.json and https://www.gstatic.com/ipranges/cloud.json)
One line per city: name|network network ..."""
import ipaddress, json, sys
from collections import defaultdict
from pathlib import Path

AWS = {"eu-central-1": "Frankfurt", "eu-central-2": "Zurich", "eu-north-1": "Stockholm", "eu-south-1": "Milan", "eu-south-2": "Madrid", "eu-west-1": "Dublin",
       "eu-west-2": "London", "eu-west-3": "Paris", "me-south-1": "Bahrain", "me-central-1": "Dubai", "il-central-1": "Tel Aviv", "af-south-1": "Cape Town",
       "us-east-1": "Virginia", "us-east-2": "Ohio", "us-west-1": "California", "us-west-2": "Oregon", "ca-central-1": "Montreal", "sa-east-1": "Sao Paulo",
       "ap-south-1": "Mumbai", "ap-southeast-1": "Singapore", "ap-southeast-2": "Sydney", "ap-northeast-1": "Tokyo", "ap-northeast-2": "Seoul", "ap-east-1": "Hong Kong"}
GCP = {"europe-west1": "Belgium", "europe-west2": "London", "europe-west3": "Frankfurt", "europe-west4": "Netherlands", "europe-west6": "Zurich", "europe-west8": "Milan",
       "europe-west9": "Paris", "europe-west10": "Berlin", "europe-west12": "Turin", "europe-southwest1": "Madrid", "europe-north1": "Finland", "europe-central2": "Warsaw",
       "me-west1": "Tel Aviv", "me-central1": "Doha", "us-east1": "South Carolina", "us-east4": "Virginia", "us-central1": "Iowa", "us-west1": "Oregon"}

nets = defaultdict(list)
for p in json.load(open(sys.argv[1], encoding="utf8"))["prefixes"]:
    # only rented machines: that is where game servers run
    if p["service"] in ("EC2", "GAMELIFT") and p["region"] in AWS:
        nets[AWS[p["region"]]].append(ipaddress.ip_network(p["ip_prefix"]))
for p in json.load(open(sys.argv[2], encoding="utf8"))["prefixes"]:
    if "ipv4Prefix" in p and p["scope"] in GCP:
        nets[GCP[p["scope"]]].append(ipaddress.ip_network(p["ipv4Prefix"]))
lines = [f"{city}|{' '.join(str(n) for n in ipaddress.collapse_addresses(list_))}" for city, list_ in sorted(nets.items())]
out = Path(__file__).resolve().parent / "look" / "regions.txt"
out.write_text("\n".join(lines) + "\n", encoding="ascii", newline="\n")
print(out.stat().st_size, "bytes,", len(lines), "cities,", sum(l.count("/") for l in lines), "networks")
