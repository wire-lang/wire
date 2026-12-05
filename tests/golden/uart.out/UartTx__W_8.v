`timescale 1ns / 1ns
module UartTx__W_8 (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire [15:0] prescale,
    output wire src_ready,
    output wire txd,
    output wire busy
);
    reg [4:0] state;
    initial state = 5'd0;
    reg [18:0] timer;
    initial timer = 19'd0;
    reg ready;
    initial ready = 1'd0;
    reg line;
    initial line = 1'd1;
    reg sending;
    initial sending = 1'd0;
    reg [7:0] shift;
    initial shift = 8'd0;
    wire _t3 = ready;
    wire _t4 = line;
    wire _t5 = sending;
    /* verilator lint_off UNUSEDSIGNAL */
    wire _t12 = 1'd0;
    /* verilator lint_on UNUSEDSIGNAL */
    wire [18:0] _t13 = 19'd0;
    wire _t14 = timer != _t13;
    wire _t15 = 1'd0;
    wire [18:0] _t16 = 19'd1;
    wire [18:0] _t17 = timer - _t16;
    wire [1:0] _t18 = state[4:3];
    wire [1:0] _t19 = 2'd0;
    wire _t20 = _t18 == _t19;
    wire _t21 = 1'd1;
    wire _t22 = 1'd0;
    wire _t23 = ~ready;
    wire _t24 = 1'd1;
    wire _t25 = 1'd0;
    wire [2:0] _t26 = 3'd0;
    wire [18:0] _t27 = {prescale, _t26};
    wire [18:0] _t28 = 19'd1;
    wire [18:0] _t29 = _t27 - _t28;
    wire [2:0] _t30 = 3'd0;
    wire [1:0] _t31 = 2'd1;
    wire [4:0] _t32 = {_t31, _t30};
    wire _t33 = src_valid ? _t23 : _t21;
    wire [18:0] _t34 = src_valid ? _t29 : timer;
    wire _t35 = src_valid ? _t24 : _t22;
    wire [7:0] _t36 = src_valid ? src_data : shift;
    wire _t37 = src_valid ? _t25 : line;
    wire [4:0] _t38 = src_valid ? _t32 : state;
    wire [2:0] _t39 = state[2:0];
    wire [1:0] _t40 = state[4:3];
    wire [1:0] _t41 = 2'd1;
    wire _t42 = _t40 == _t41;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [2:0] _t43 = state[2:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire _t44 = shift[0];
    wire _t45 = 1'd1;
    wire [7:0] _t46 = shift >> _t45;
    wire [2:0] _t47 = 3'd0;
    wire [18:0] _t48 = {prescale, _t47};
    wire [18:0] _t49 = 19'd1;
    wire [18:0] _t50 = _t48 - _t49;
    wire [2:0] _t51 = 3'd7;
    wire _t52 = _t39 == _t51;
    wire [1:0] _t53 = 2'd2;
    wire [2:0] _t54 = 3'd0;
    wire [4:0] _t55 = {_t53, _t54};
    wire [2:0] _t56 = 3'd1;
    wire [2:0] _t57 = _t39 + _t56;
    wire [1:0] _t58 = 2'd1;
    wire [4:0] _t59 = {_t58, _t57};
    wire [4:0] _t60 = _t52 ? _t55 : _t59;
    wire _t61 = 1'd1;
    wire [2:0] _t62 = 3'd0;
    wire [18:0] _t63 = {prescale, _t62};
    wire [1:0] _t64 = 2'd0;
    wire [2:0] _t65 = 3'd0;
    wire [4:0] _t66 = {_t64, _t65};
    wire [18:0] _t67 = _t42 ? _t50 : _t63;
    wire [7:0] _t68 = _t42 ? _t46 : shift;
    wire _t69 = _t42 ? _t44 : _t61;
    wire [4:0] _t70 = _t42 ? _t60 : _t66;
    wire _t71 = _t20 ? _t33 : ready;
    wire [18:0] _t72 = _t20 ? _t34 : _t67;
    wire _t73 = _t20 ? _t35 : sending;
    wire [7:0] _t74 = _t20 ? _t36 : _t68;
    wire _t75 = _t20 ? _t37 : _t69;
    wire [4:0] _t76 = _t20 ? _t38 : _t70;
    wire _t77 = _t14 ? _t15 : _t71;
    wire [18:0] _t78 = _t14 ? _t17 : _t72;
    wire _t79 = _t14 ? sending : _t73;
    wire [7:0] _t80 = _t14 ? shift : _t74;
    wire _t81 = _t14 ? line : _t75;
    wire [4:0] _t82 = _t14 ? state : _t76;
    always @(posedge clk) begin
        if (rst) begin
            state <= 5'd0;
            timer <= 19'd0;
            ready <= 1'd0;
            line <= 1'd1;
            sending <= 1'd0;
        end else begin
            state <= _t82;
            timer <= _t78;
            ready <= _t77;
            line <= _t81;
            sending <= _t79;
        end
    end
    always @(posedge clk) begin
        shift <= _t80;
    end
    assign src_ready = _t3;
    assign txd = _t4;
    assign busy = _t5;
endmodule
