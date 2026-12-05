`timescale 1ns / 1ns
module Moore__S_5State__I_7Control__O_5State__step_10next_state__out_7current__init_x8__D_Fpga (
    input wire clk,
    input wire [4:0] x,
    output wire [3:0] y
);
    reg [3:0] state;
    initial state = 4'd8;
    wire [3:0] _t1 = state;
    wire _t3 = x[4];
    wire _t4 = ~_t3;
    wire [3:0] _t5 = 4'd8;
    wire [3:0] _t6 = 4'd1;
    wire _t7 = state == _t6;
    wire [3:0] _t8 = 4'd2;
    wire [3:0] _t9 = 4'd2;
    wire _t10 = state == _t9;
    wire _t11 = x[3];
    wire [3:0] _t12 = 4'd2;
    wire [3:0] _t13 = 4'd4;
    wire [3:0] _t14 = _t11 ? _t12 : _t13;
    wire [3:0] _t15 = 4'd4;
    wire _t16 = state == _t15;
    wire _t17 = x[0];
    wire [3:0] _t18 = 4'd8;
    wire [3:0] _t19 = 4'd1;
    wire [3:0] _t20 = _t17 ? _t18 : _t19;
    wire _t21 = x[1];
    wire _t22 = x[3];
    wire _t23 = _t21 | _t22;
    wire _t24 = x[2];
    wire _t25 = _t23 | _t24;
    wire [3:0] _t26 = 4'd8;
    wire [3:0] _t27 = 4'd1;
    wire [3:0] _t28 = _t25 ? _t26 : _t27;
    wire [3:0] _t29 = _t16 ? _t20 : _t28;
    wire [3:0] _t30 = _t10 ? _t14 : _t29;
    wire [3:0] _t31 = _t7 ? _t8 : _t30;
    wire [3:0] _t32 = _t4 ? _t5 : _t31;
    always @(posedge clk) begin
        state <= _t32;
    end
    assign y = _t1;
endmodule
