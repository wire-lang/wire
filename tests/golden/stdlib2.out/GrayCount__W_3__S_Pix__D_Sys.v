`timescale 1ns / 1ns
module GrayCount__W_3__S_Pix__D_Sys (
    input wire clk,
    input wire rst,
    input wire pclk,
    input wire prst,
    input wire [2:0] x,
    output wire [2:0] y
);
    reg [2:0] code;
    initial code = 3'd0;
    reg [2:0] first;
    initial first = 3'd0;
    reg [2:0] second;
    initial second = 3'd0;
    wire [1:0] _t34 = 2'd2;
    wire [2:0] _t35 = second >> _t34;
    wire _t36 = ^_t35;
    wire [1:0] _t25 = second[2:1];
    wire _t22 = 1'd0;
    wire [2:0] _t23 = second >> _t22;
    wire _t24 = ^_t23;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t26 = {_t25, _t24};
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t32 = _t26[2];
    wire _t27 = 1'd1;
    wire [2:0] _t28 = second >> _t27;
    wire _t29 = ^_t28;
    wire _t30 = _t26[0];
    wire [1:0] _t31 = {_t29, _t30};
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t33 = {_t32, _t31};
    /* verilator lint_on UNUSEDSIGNAL */
    wire [1:0] _t37 = _t33[1:0];
    wire [2:0] _t38 = {_t36, _t37};
    wire [2:0] _t1 = _t38;
    wire [2:0] _t5 = x;
    wire _t6;
    wire [2:0] _t7 = x;
    wire [2:0] _t8;
    wire [2:0] _t9 = 3'd1;
    wire [2:0] _t10 = _t8 + _t9;
    wire _t11 = x == _t10;
    wire _t12 = _t6 | _t11;
    wire [2:0] _t13 = x;
    wire [2:0] _t14;
    wire [2:0] _t15 = 3'd1;
    wire [2:0] _t16 = _t14 - _t15;
    wire _t17 = x == _t16;
    wire _t18 = _t12 | _t17;
    wire _t19 = 1'd1;
    wire [2:0] _t20 = x >> _t19;
    wire [2:0] _t21 = x ^ _t20;
    always @(posedge clk) begin
        if (rst) begin
            first <= 3'd0;
            second <= 3'd0;
        end else begin
            first <= code;
            second <= first;
        end
    end
    always @(posedge pclk) begin
        if (prst) begin
            code <= 3'd0;
        end else begin
            code <= _t21;
        end
    end
    stable__T_u3__D_Pix _i0 (.pclk(pclk), .prst(prst), .x(_t5), .y(_t6));
    past__N_1__T_u3__D_Pix _i1 (.pclk(pclk), .prst(prst), .x(_t7), .y(_t8));
    past__N_1__T_u3__D_Pix _i2 (.pclk(pclk), .prst(prst), .x(_t13), .y(_t14));
`ifndef SYNTHESIS
    always @(posedge pclk) begin
        if (!(prst)) begin
            if (!_t18) $error("the count changes by more than one between edges");
        end
    end
`endif
    assign y = _t1;
endmodule
