"""Grades agent answers. Usage: python grade.py answers.json agent_answers.json questions.json"""
import json,sys
ans={a['id']:a for a in json.load(open(sys.argv[1]))}
got={a['id']:a for a in json.load(open(sys.argv[2]))}
q={x['id']:x['question'] for x in json.load(open(sys.argv[3]))['questions']}
ok=0; rows=[]
for i,a in ans.items():
    g=got.get(i,{}).get('answer'); k=a['kind']; w=a['answer']
    try:
        if k=='int': c=int(round(float(g)))==w
        elif k=='str': c=str(g).strip()==w
        elif k=='set': c=sorted(map(str,g if isinstance(g,list) else [g]))==w
        elif k=='pair': c=all(abs(float(x)-y)<=0.005 for x,y in zip(g,w)) and len(g)==2
    except Exception: c=False
    ok+=c; rows.append((i,c,w,g,got.get(i,{}).get('tool_calls'),got.get(i,{}).get('reasoning')))
for r in rows: print(r)
print(f"score {ok}/{len(ans)}")
