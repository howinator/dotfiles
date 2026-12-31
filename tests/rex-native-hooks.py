import json
from uuid import uuid4
import subprocess
import unittest
from rex_fixture import BIN, Native, REX


class Hook(Native):
    def setUp(self):
        super().setUp()
        self.t=dict(id="one",name="Task",lead=False,window="window:task",adopted=True)
        self.p=dict(id="p",name="Demo",sid="session:project",tasks=[self.t],revision=0)
        (self.projects/"p").mkdir()
        self.index=self.projects/"index.json"
        self.save()
        self.thread=str(uuid4())
        self.payload=dict(session_id=self.thread)
        self.fake("rex",'''if args[0]=="__internal": reply(args)\n'''+REX)

    def save(self):
        self.put(self.index,{"p":self.p})

    def hook(self,*args,ok=True):
        return self.invoke("hook",*args,text=json.dumps(self.payload),ok=ok)

    def test_guard(self):
        self.payload["tool_input"]=dict(command=" ".join(["rex","session","rename","name"]))
        self.hook("--guard-rename")
        self.t["main_agent"]=dict(block=self.here["block_id"],thread=self.thread)
        self.save()
        self.hook("--guard-rename")
        self.payload["session_id"]=str(uuid4())
        r=subprocess.run([BIN,"hook","--guard-rename"],input=json.dumps(self.payload),env=self.env,
                        cwd=self.home,capture_output=True,text=True)
        self.assertEqual(r.returncode,2)
        self.assertIn("Cannot rename",r.stderr)
        self.payload["tool_input"]["command"]="rex window rename test"
        self.hook("--guard-rename")
        self.assertFalse(self.calls("session"))

    def test_start_reservation_and_notices(self):
        self.t["main_agent"]=dict(block=self.here["block_id"],starting=True)
        self.save()
        out=self.hook("--session-start")
        self.assertIn("--feature-session-naming=false",out)
        self.assertIn("You are not project lead",out)
        self.assertEqual(self.read(self.index)["p"]["tasks"][0]["main_agent"]["thread"],self.thread)
        self.assertIn("This session is shared",self.hook("--joined"))
        self.assertEqual("",self.hook("--joined"))
        self.payload["session_id"]=str(uuid4())
        self.assertIn("Secondary pane",self.hook("--joined"))

    def test_secondary_and_non_rex(self):
        self.put(self.index,{})
        self.assertIn("--feature-session-naming=false",self.hook("--session-start"))
        self.env.pop("REX_BLOCK")
        self.assertNotIn("--feature-session-naming=false",self.hook("--session-start"))
        self.assertEqual(self.hook("--joined"),"")

    def test_detached_and_claims(self):
        self.t["main_agent"]=dict(block=self.here["block_id"],thread=self.thread)
        self.p["claim_change"]=dict(id="later",message="claim update")
        self.save()
        self.assertIn("claim update",self.hook("--joined"))
        self.assertEqual(self.hook("--joined"),"")
        self.t.update(detached="session:away",detached_window=self.t.pop("window"))
        self.save()
        self.here["session_id"]="session:away"
        self.put("identity",self.here)
        self.assertIn("You left Rex project Demo",self.hook("--joined"))
        self.assertEqual(self.hook("--joined"),"")


if __name__=="__main__":
    unittest.main()
