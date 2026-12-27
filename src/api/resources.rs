use super::*;
use crate::core::{CellType,StorageTier,BasicCellInventory};

/// Standard ME cell with a custom resource type and an optional admission rule.
/// The rule applies to inserts, including simulated and void-card inserts.
#[derive(Clone,Copy)]
pub struct ResourceCell {
    pub item: ItemKey,
    pub kind: &'static str,
    pub kib: u32,
    pub types: u8,
    pub accepts: fn(&AeKey)->bool,
}
impl ResourceCell {
    fn spec(&self)->Option<CellType>{
        let kind=resource_type(self.kind)?;
        let tier=StorageTier::ALL.into_iter().find(|t|t.bytes==i64::from(self.kib)*1024)?;
        if !(1..=63).contains(&self.types){return None;}
        let mut spec=CellType::fluid_cell(tier);
        spec.key_type=KeyType::Custom(kind.id);
        spec.total_types=i32::from(self.types);
        Some(spec)
    }
    fn inventory(&self,s:&ItemStack)->Option<BasicCellInventory>{
        if !self.is_cell(s) || s.count()!=1{return None;}
        let mut inv=storage::inventory_for_type(s,self.spec()?)?;
        if inv.used_bytes()>inv.total_bytes() || inv.stacks().iter().any(|(k,_)|!(self.accepts)(k)){return None;}
        inv.accepts=Some(Box::new(self.accepts));
        Some(inv)
    }
}
/// Register the resource type first. Use a unique namespaced handler id per cell.
pub fn register_resource_cell(name:&'static str,cell:ResourceCell)->bool{
    if !name.contains(':') || Identifier::parse(name).is_err() || cell.spec().is_none(){return false;}
    register_cell_handler(name,cell);
    true
}
impl CellHandler for ResourceCell {
    fn is_cell(&self,s:&ItemStack)->bool{s.item()==self.item}
    fn configurable(&self)->bool{true}
    fn idle_milli_ae(&self,_:&ItemStack)->u32{self.spec().map_or(0,|c|(c.idle_drain*1000.) as u32)}
    fn indicator(&self,s:&ItemStack)->CellState{self.inventory(s).map_or(CellState::Absent,|i|i.status())}
    fn resource_cell(&self)->Option<ResourceCell>{Some(*self)}
    fn open(&self,_:&dyn Host,s:&ItemStack)->Option<Box<dyn StorageCell>>{Some(Box::new(self.inventory(s)?))}
}
pub(crate) fn custom_cell(s:&ItemStack)->Option<CellType>{cell_handler(s)?.resource_cell()?.spec()}

pub(super) fn plain_key(kind:&str,id:&str)->Option<AeKey>{
    if id.len()>256 || kind.len()>256 || !id.contains(':'){return None;}
    AeKey::custom(kind,id,"")
}

type Port = Capability<dyn ResourcePort>;
const MAX_PORT_SLOTS:u32=256;

pub(crate) fn port_keys(h:&mut dyn ServerHost,port:&Port)->Vec<(AeKey,i64)> {
    let kind=port.kind(h);
    if resource_type(&kind).is_none(){return Vec::new();}
    let mut keys=Vec::new();
    for slot in 0..port.slots(h).min(MAX_PORT_SLOTS){
        if let Some(key)=plain_key(&kind,&port.resource(h,slot)){
            let amount=port.amount(h,slot);
            if amount>0{keys.push((key,amount));}
        }
    }
    keys
}

/// One transfer with a side-bound port. Discard the snapshot on any mismatch.
pub(crate) fn move_resource(h:&mut dyn ServerHost,net:&PoweredStorage,store:&mut Storage,
    port:&Port,key:&AeKey,requested:u32,into_grid:bool)->u32{
    let KeyType::Custom(kind)=key.key_type() else{return 0};
    if !key.components().is_empty() || port.kind(h)!=kind || requested==0{return 0;}
    let rate=key.key_type().amount_per_operation() as u32;
    let limit=net.item_limit(h,requested.div_ceil(rate)).saturating_mul(rate).min(requested);
    if limit==0{return 0;}
    let max=if into_grid{store.insert_mode(h,key,limit,Actionable::Simulate)}
        else{store.extract(key,limit,Actionable::Simulate)};
    if max==0 || max>limit{return 0;}
    h.transaction(|h,tx|{
        let amount=if into_grid{port.extract(h,tx,key.id(),max)}else{port.insert(h,tx,key.id(),max)};
        if amount==0 || amount>max{return Err(());}
        let actual=if into_grid{store.insert(h,key,amount)}else{store.extract(key,amount,Actionable::Modulate)};
        if actual!=amount || !net.pay(h,tx,amount.div_ceil(rate)){return Err(());}
        for be in store.write(h,tx)?{be.set_changed(h).map_err(|_|())?;}
        Ok(amount)
    }).unwrap_or(0)
}

pub(crate) fn container_filter(h:&mut dyn ServerHost,place:&ItemPlace)->Option<AeKey>{
    let port=place.capability(h,&ITEM_RESOURCE_PORT)?;
    port_keys(h,&port).into_iter().next().map(|v|v.0)
}

pub(crate) fn container_click(h:&mut dyn ServerHost,net:&PoweredStorage,store:&mut Storage,
    cursor:&ItemPlace,selected:Option<&AeKey>,deposit:bool)->bool{
    let selected=selected.filter(|k|matches!(k.key_type(),KeyType::Custom(_)));
    if !deposit && selected.is_none(){return false;}
    let Some(port)=cursor.capability(h,&ITEM_RESOURCE_PORT) else{return selected.is_some()};
    if deposit{
        let Some((key,n))=port_keys(h,&port).into_iter().next() else{return selected.is_some()};
        move_resource(h,net,store,&port,&key,clamp(n),true);
    }else if let Some(key)=selected{
        move_resource(h,net,store,&port,key,u32::MAX,false);
    }
    true
}

/// A storage bus takes a snapshot. Probe the provider inside a transaction
/// that always aborts, then recheck every delta in the final transaction.
pub(crate) struct PortStorage{
    port:Port, kind:&'static str, config:crate::buses::StorageBusConfig,
    stock:std::collections::BTreeMap<AeKey,i64>,
    delta:std::collections::BTreeMap<AeKey,i64>,
    room:Option<(AeKey,i64)>,
}
impl PortStorage{
    pub(crate) fn new(h:&mut dyn ServerHost,port:Port,config:crate::buses::StorageBusConfig)->Option<Self>{
        let kind=resource_type(&port.kind(h))?.id;
        let mut stock=std::collections::BTreeMap::<AeKey,i64>::new();
        for (k,n) in port_keys(h,&port){
            let total=stock.entry(k).or_default();
            *total=total.checked_add(n)?;
        }
        Some(Self{port,kind,config,stock,delta:Default::default(),room:None})
    }
    fn accepts(&self,k:&AeKey)->bool{
        k.key_type()==KeyType::Custom(self.kind) && k.components().is_empty()
            && (self.config.filter.is_empty() || self.config.filter.is_listed(k)!=self.config.inverted)
    }
    pub(crate) fn prepare(&mut self,h:&mut dyn ServerHost,k:&AeKey){
        self.room=None;
        if !self.config.insert || !self.accepts(k){return;}
        let n=h.transaction(|h,tx|Err::<(),u32>(self.port.insert(h,tx,k.id(),u32::MAX))).unwrap_err();
        self.room=Some((k.clone(),i64::from(n)));
    }
    pub(crate) fn commit(&mut self,h:&mut dyn ServerHost,tx:&Transaction)->Result<(),()>{
        for (key,delta) in &self.delta{
            if *delta==0{continue;}
            let n=u32::try_from(delta.unsigned_abs()).map_err(|_|())?;
            let moved=if *delta>0{self.port.insert(h,tx,key.id(),n)}else{self.port.extract(h,tx,key.id(),n)};
            if moved!=n{return Err(());}
        }
        self.delta.clear();
        Ok(())
    }
}
impl crate::grid::MeStorage for PortStorage{
    fn insert(&mut self,k:&AeKey,n:i64,mode:Actionable)->i64{
        let Some((_,room))=self.room.as_ref().filter(|(key,_)|key==k) else{return 0;};
        let change=self.delta.get(k).copied().unwrap_or(0);
        let have=self.stock.get(k).copied().unwrap_or(0);
        let n=n.min(room.saturating_sub(change)).min(i64::MAX-have).max(0);
        if n>0 && mode==Actionable::Modulate{
            *self.delta.entry(k.clone()).or_default()+=n;
            *self.stock.entry(k.clone()).or_default()+=n;
        }
        n
    }
    fn extract(&mut self,k:&AeKey,n:i64,mode:Actionable)->i64{
        if !self.config.extract || (self.config.filter_extract && !self.accepts(k)){return 0;}
        let n=n.min(self.stock.get(k).copied().unwrap_or(0)).max(0);
        if n>0 && mode==Actionable::Modulate{
            *self.delta.entry(k.clone()).or_default()-=n;
            *self.stock.entry(k.clone()).or_default()-=n;
        }
        n
    }
    fn available_stacks(&self,out:&mut crate::core::KeyCounter){
        if !self.config.extract && !self.config.show_inaccessible{return;}
        for (k,&n) in &self.stock{
            if n>0 && (!self.config.filter_extract || self.accepts(k)){out.add(k,n);}
        }
    }
    fn is_preferred_for(&self,k:&AeKey)->bool{
        self.accepts(k) && (!self.config.filter.is_empty() || self.stock.get(k).copied().unwrap_or(0)>0)
    }
    fn as_any(&mut self)->&mut dyn std::any::Any{self}
}

#[cfg(test)]
mod tests {
    use super::*;
    use mod_api::testing::FakeHost;
    const KIND: &str = "test_05:chemical";
    fn fixture() -> (FakeHost, ResourceCell, ItemStack, AeKey) {
        let mut h=FakeHost::new();
        h.registries.resolve_items([Identifier::parse("test_05:cell").unwrap()]).unwrap();
        let stack=storage::item_stack(&h,"test_05:cell",1).unwrap();
        assert!(register_resource_type(ResourceType{id:KIND,unit:"B",per_unit:1000,per_ae:125,per_byte:8000}));
        let def=ResourceCell{item:stack.item(),kind:KIND,kib:1,types:5,accepts:|k|k.id()!="mekanism:nuclear_waste"};
        (h,def,stack,plain_key(KIND,"mekanism:oxygen").unwrap())
    }

    #[test]
    fn chemistry_capacity_and_persistence() {
        let (h,def,mut stack,k)=fixture();
        let mut inv=def.open(&h,&stack).unwrap();
        assert_eq!(inv.capacity(),Some(8_128_000));
        assert_eq!(inv.insert(&k,i64::MAX,Actionable::Simulate),8_128_000);
        assert_eq!(inv.status(),CellState::Empty);
        assert_eq!(inv.insert(&k,1000,Actionable::Modulate),1000);
        assert_eq!(inv.extract(&k,250,Actionable::Modulate),250);
        assert!(inv.persist(&h,&mut stack));
        assert!(inv.persist(&h,&mut stack));
        let mut again=def.open(&h,&stack).unwrap();
        assert_eq!(again.stacks(),[(k.clone(),750)]);
        assert!(again.is_preferred_for(&k));
        assert_eq!(again.extract(&k,-1,Actionable::Modulate),0);
        assert_eq!(again.insert(&k,-2,Actionable::Modulate),0);
        assert_eq!(again.stacks(),[(k,750)]);
    }

    #[test]
    fn custom_types_and_policy_are_enforced() {
        let (h,def,stack,k)=fixture();
        let mut inv=def.open(&h,&stack).unwrap();
        let bad=plain_key(KIND,"mekanism:nuclear_waste").unwrap();
        for mode in [Actionable::Modulate,Actionable::Simulate] {
            assert_eq!(inv.insert(&bad,1,mode),0);
            assert_eq!(inv.insert(&AeKey::fluid(k.id(),""),1,mode),0);
        }
        for i in 0..6{
            let key=plain_key(KIND,&format!("test_05:gas_{i}")).unwrap();
            assert_eq!(inv.insert(&key,125,Actionable::Modulate),if i<5{125}else{0});
        }
        assert_eq!(inv.status(),CellState::TypesFull);
        assert_eq!(inv.stacks().len(),5);
    }

    #[test]
    fn invalid_custom_cell_configuration_fails_closed() {
        let (_,def,stack,_)=fixture();
        for bad in [ResourceCell{kib:3,..def},ResourceCell{types:0,..def},ResourceCell{types:64,..def},
                    ResourceCell{kind:"unknown:kind",..def}] {
            assert!(bad.inventory(&stack).is_none());
        }
        assert!(plain_key(KIND,"oxygen").is_none());
        assert!(plain_key(KIND,"minecraft:bad|id").is_none());
        assert!(plain_key("ae2:f","minecraft:water").is_none());
        for size in [1,4,16,64,256]{
            let c=ResourceCell{kib:size,..def};
            assert_eq!(c.inventory(&stack).unwrap().capacity(),Some(i64::from(size)*8_128_000));
        }
    }
}
