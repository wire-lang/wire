`timescale 1ns / 1ns
module Pointer__A_4__RESET_STOP_false__D_Wr (
    input wire wclk,
    input wire wrst_n,
    input wire inc,
    input wire [4:0] limit,
    output wire stop,
    /* verilator lint_off SYMRSVDWORD */
    output wire near,
    /* verilator lint_on SYMRSVDWORD */
    output wire [3:0] addr,
    output wire [4:0] ptr
);
    /* verilator lint_off SYNCASYNCNET */
    reg [4:0] count;
    reg [4:0] code;
    reg at_limit;
    reg before_limit;
    wire _t2 = at_limit;
    wire _t3 = before_limit;
    wire [3:0] _t33 = count[3:0];
    wire [3:0] _t4 = _t33;
    wire [4:0] _t5 = code;
    wire _t10 = ~at_limit;
    wire _t11 = inc & _t10;
    wire [4:0] _t12 = 5'd1;
    wire [4:0] _t13 = count + _t12;
    wire [4:0] _t14 = _t11 ? _t13 : count;
    wire [4:0] next = _t14;
    wire _t16 = 1'd1;
    wire [4:0] _t17 = next >> _t16;
    wire [4:0] _t18 = next ^ _t17;
    wire _t19 = 1'd1;
    wire [4:0] _t20 = next >> _t19;
    wire [4:0] _t21 = next ^ _t20;
    wire _t22 = _t21 == limit;
    wire [4:0] _t23 = 5'd1;
    wire [4:0] _t24 = next + _t23;
    wire _t25 = 1'd1;
    wire [4:0] _t26 = _t24 >> _t25;
    wire [4:0] _t27 = _t24 ^ _t26;
    wire _t28 = _t27 == limit;
    wire _t29 = 1'd1;
    wire [4:0] _t30 = count >> _t29;
    wire [4:0] _t31 = count ^ _t30;
    wire _t32 = code == _t31;
    always @(posedge wclk or negedge wrst_n) begin
        if (!wrst_n) begin
            count <= 5'd0;
            code <= 5'd0;
            at_limit <= 1'd0;
            before_limit <= 1'd0;
        end else begin
            count <= next;
            code <= _t18;
            at_limit <= _t22;
            before_limit <= _t28;
        end
    end
`ifndef SYNTHESIS
    always @(posedge wclk) begin
        if (!(!wrst_n)) begin
            if (!_t32) $error("the pointer is not the Gray code of the count");
        end
    end
`endif
    assign stop = _t2;
    assign near = _t3;
    assign addr = _t4;
    assign ptr = _t5;
    /* verilator lint_on SYNCASYNCNET */
endmodule
