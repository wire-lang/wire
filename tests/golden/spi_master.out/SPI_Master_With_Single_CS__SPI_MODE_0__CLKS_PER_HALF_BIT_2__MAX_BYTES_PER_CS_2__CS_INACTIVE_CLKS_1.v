`timescale 1ns / 1ns
module SPI_Master_With_Single_CS__SPI_MODE_0__CLKS_PER_HALF_BIT_2__MAX_BYTES_PER_CS_2__CS_INACTIVE_CLKS_1 (
    input wire i_Clk,
    input wire i_Rst_L,
    input wire [1:0] i_TX_Count,
    input wire [7:0] i_TX_Byte,
    input wire i_TX_DV,
    input wire i_SPI_MISO,
    output wire o_TX_Ready,
    output wire [1:0] o_RX_Count,
    output wire o_RX_DV,
    output wire [7:0] o_RX_Byte,
    output wire o_SPI_Clk,
    output wire o_SPI_MOSI,
    output wire o_SPI_CS_n
);
    /* verilator lint_off SYNCASYNCNET */
    reg [3:0] state;
    reg cs_n;
    reg [1:0] rx_count;
    wire _t72 = ~i_TX_DV;
    wire [1:0] _t73 = state[3:2];
    wire [1:0] _t74 = 2'd0;
    wire _t75 = _t73 == _t74;
    wire _t76 = 1'd1;
    wire [1:0] _t78 = state[3:2];
    wire [1:0] _t79 = 2'd1;
    wire _t80 = _t78 == _t79;
    wire _t14;
    wire [1:0] _t77 = state[1:0];
    wire [1:0] _t82 = 2'd0;
    wire _t83 = _t77 != _t82;
    wire _t84 = _t14 & _t83;
    wire _t85 = 1'd0;
    wire _t86 = _t80 ? _t84 : _t85;
    wire _t87 = _t75 ? _t76 : _t86;
    wire _t88 = _t72 & _t87;
    wire _t4 = _t88;
    wire [1:0] _t5 = rx_count;
    wire _t15;
    wire _t6 = _t15;
    wire [7:0] _t16;
    wire [7:0] _t7 = _t16;
    wire _t17;
    wire _t8 = _t17;
    wire _t18;
    wire _t9 = _t18;
    wire _t10 = cs_n;
    wire [7:0] _t11 = i_TX_Byte;
    wire _t12 = i_TX_DV;
    wire _t13 = i_SPI_MISO;
    wire [1:0] _t22 = state[3:2];
    wire [1:0] _t23 = 2'd0;
    wire _t24 = _t22 == _t23;
    wire _t25 = 1'd0;
    wire [1:0] _t26 = 2'd1;
    wire [1:0] _t27 = i_TX_Count - _t26;
    wire [1:0] _t28 = 2'd1;
    wire [3:0] _t29 = {_t28, _t27};
    wire _t30 = i_TX_DV ? _t25 : cs_n;
    wire [3:0] _t31 = i_TX_DV ? _t29 : state;
    wire [1:0] _t32 = state[1:0];
    wire [1:0] _t33 = state[3:2];
    wire [1:0] _t34 = 2'd1;
    wire _t35 = _t33 == _t34;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [1:0] _t36 = state[1:0];
    /* verilator lint_on UNUSEDSIGNAL */
    wire [1:0] _t37 = 2'd0;
    wire _t38 = _t32 != _t37;
    wire [1:0] _t39 = 2'd1;
    wire [1:0] _t40 = _t32 - _t39;
    wire [1:0] _t41 = 2'd1;
    wire [3:0] _t42 = {_t41, _t40};
    wire [3:0] _t43 = i_TX_DV ? _t42 : state;
    wire _t44 = 1'd1;
    wire [1:0] _t45 = 2'd1;
    wire [1:0] _t46 = 2'd2;
    wire [3:0] _t47 = {_t46, _t45};
    wire _t48 = _t38 ? cs_n : _t44;
    wire [3:0] _t49 = _t38 ? _t43 : _t47;
    wire _t50 = _t14 ? _t48 : cs_n;
    wire [3:0] _t51 = _t14 ? _t49 : state;
    wire [1:0] _t52 = state[1:0];
    wire [1:0] _t53 = 2'd0;
    wire _t54 = _t52 != _t53;
    wire [1:0] _t55 = 2'd1;
    wire [1:0] _t56 = _t52 - _t55;
    wire [1:0] _t57 = 2'd2;
    wire [3:0] _t58 = {_t57, _t56};
    wire [1:0] _t59 = 2'd0;
    wire [1:0] _t60 = 2'd0;
    wire [3:0] _t61 = {_t59, _t60};
    wire [3:0] _t62 = _t54 ? _t58 : _t61;
    wire _t63 = _t35 ? _t50 : cs_n;
    wire [3:0] _t64 = _t35 ? _t51 : _t62;
    wire _t65 = _t24 ? _t30 : _t63;
    wire [3:0] _t66 = _t24 ? _t31 : _t64;
    wire [1:0] _t67 = 2'd0;
    wire [1:0] _t68 = 2'd1;
    wire [1:0] _t69 = rx_count + _t68;
    wire [1:0] _t70 = _t15 ? _t69 : rx_count;
    wire [1:0] _t71 = cs_n ? _t67 : _t70;
    /* verilator lint_off UNUSEDSIGNAL */
    wire [1:0] _t81 = state[1:0];
    /* verilator lint_on UNUSEDSIGNAL */
    always @(posedge i_Clk or negedge i_Rst_L) begin
        if (!i_Rst_L) begin
            state <= 4'd0;
            cs_n <= 1'd1;
        end else begin
            state <= _t66;
            cs_n <= _t65;
        end
    end
    always @(posedge i_Clk) begin
        rx_count <= _t71;
    end
    SPI_Master__SPI_MODE_0__CLKS_PER_HALF_BIT_2 master (.i_Clk(i_Clk), .i_Rst_L(i_Rst_L), .i_TX_Byte(_t11), .i_TX_DV(_t12), .i_SPI_MISO(_t13), .o_TX_Ready(_t14), .o_RX_DV(_t15), .o_RX_Byte(_t16), .o_SPI_Clk(_t17), .o_SPI_MOSI(_t18));
    assign o_TX_Ready = _t4;
    assign o_RX_Count = _t5;
    assign o_RX_DV = _t6;
    assign o_RX_Byte = _t7;
    assign o_SPI_Clk = _t8;
    assign o_SPI_MOSI = _t9;
    assign o_SPI_CS_n = _t10;
    /* verilator lint_on SYNCASYNCNET */
endmodule
